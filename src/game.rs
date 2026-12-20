//! Fixed-tick rules for a fictional cabinet game. The core never reads a clock or device.

pub const TICKS_PER_SECOND: u32 = 60;
pub const FUEL_MAX: i32 = 100;
pub const LEG_HALF_WIDTH: i32 = 10;
pub const SAFE_VX: i32 = 24;
pub const SAFE_VY: i32 = 34;
pub const SAFE_ANGLE: i32 = 12;
pub const SAFE_SPIN: i32 = 16;
pub const MAX_SPIN: i32 = 96;
const DRY_MASS: i32 = 2000;

// Both jets deliver fixed arcade force; a burn consumes its propellant after
// that tick's acceleration has been sampled at the pre-burn mass.
pub fn main_authority(mass: i32) -> i32 {
    198_000 / mass.max(DRY_MASS)
}

pub fn turn_authority(mass: i32) -> i32 {
    672_000 / mass.max(DRY_MASS)
}

// Velocity is stored in 1/60 unit/s; position in 1/3600 unit. One tick then
// adds acceleration to velocity and velocity to position with no discarded remainder.
const RATE: i32 = TICKS_PER_SECOND as i32;
const UNIT: i32 = RATE * RATE;
const WORLD_WIDTH: i32 = 1000;
const TRIG_SCALE: i32 = 1024;
const SIN_QUARTER: [i32; 91] = [
    0, 18, 36, 54, 71, 89, 107, 125, 143, 160, 178, 195, 213, 230, 248, 265, 282, 299, 316, 333,
    350, 367, 384, 400, 416, 433, 449, 465, 481, 496, 512, 527, 543, 558, 573, 587, 602, 616, 630,
    644, 658, 672, 685, 698, 711, 724, 737, 749, 761, 773, 784, 796, 807, 818, 828, 839, 849, 859,
    868, 878, 887, 896, 904, 912, 920, 928, 935, 943, 949, 956, 962, 968, 974, 979, 984, 989, 994,
    998, 1002, 1005, 1008, 1011, 1014, 1016, 1018, 1020, 1022, 1023, 1023, 1024, 1024,
];

// Positive angles turn clockwise from upright. The table stores a single quadrant.
fn sine(degrees: i32) -> i32 {
    match degrees.rem_euclid(360) {
        a @ 0..=90 => SIN_QUARTER[a as usize],
        a @ 91..=180 => SIN_QUARTER[(180 - a) as usize],
        a @ 181..=270 => -SIN_QUARTER[(a - 180) as usize],
        a => -SIN_QUARTER[(360 - a) as usize],
    }
}

/// Acceleration for one engine burn at this heading, in screen coordinates.
pub fn engine_accel(angle: i32, authority: i32) -> (i32, i32) {
    (
        sine(angle) * authority / TRIG_SCALE,
        -sine(angle + 90) * authority / TRIG_SCALE,
    )
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Course {
    TrainingFlats,
    CraterRim,
    NeedleValley,
    SwitchbackBasin,
}

impl Course {
    pub const ALL: [Self; 4] = [
        Self::TrainingFlats,
        Self::CraterRim,
        Self::NeedleValley,
        Self::SwitchbackBasin,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::TrainingFlats => "Training Flats",
            Self::CraterRim => "Crater Rim",
            Self::NeedleValley => "Needle Valley",
            Self::SwitchbackBasin => "Switchback Basin",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::TrainingFlats => "training-flats",
            Self::CraterRim => "crater-rim",
            Self::NeedleValley => "needle-valley",
            Self::SwitchbackBasin => "switchback-basin",
        }
    }

    fn gravity(self) -> i32 {
        match self {
            Self::TrainingFlats => 14,
            Self::CraterRim => 21,
            Self::NeedleValley => 28,
            Self::SwitchbackBasin => 24,
        }
    }

    fn landing_bonus(self) -> i32 {
        match self {
            Self::TrainingFlats => 500,
            Self::CraterRim => 750,
            Self::NeedleValley => 1000,
            Self::SwitchbackBasin => 1250,
        }
    }

    pub fn turn_capacity(self) -> i32 {
        match self {
            Self::TrainingFlats => 390,
            Self::CraterRim => 330,
            Self::NeedleValley => 264,
            Self::SwitchbackBasin => 300,
        }
    }

    pub fn main_capacity(self) -> i32 {
        match self {
            Self::TrainingFlats => 510,
            Self::CraterRim => 448,
            Self::NeedleValley => 336,
            Self::SwitchbackBasin => 385,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayoutFamily {
    Development,
    Validation,
    Holdout,
}

impl LayoutFamily {
    pub fn slug(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::Validation => "validation",
            Self::Holdout => "holdout",
        }
    }

    pub fn parse(slug: &str) -> Option<Self> {
        match slug {
            "development" => Some(Self::Development),
            "validation" => Some(Self::Validation),
            "holdout" => Some(Self::Holdout),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Coast,
    RotateLeft,
    RotateRight,
    Thrust,
    ThrustLeft,
    ThrustRight,
}

impl Action {
    pub fn from_input(left: bool, right: bool, thrust: bool) -> Self {
        match (left, right, thrust) {
            (true, false, false) => Self::RotateLeft,
            (true, false, true) => Self::ThrustLeft,
            (false, true, false) => Self::RotateRight,
            (false, true, true) => Self::ThrustRight,
            (_, _, true) => Self::Thrust,
            (_, _, false) => Self::Coast,
        }
    }

    pub fn rotation(self) -> i32 {
        match self {
            Self::RotateLeft | Self::ThrustLeft => -1,
            Self::RotateRight | Self::ThrustRight => 1,
            Self::Coast | Self::Thrust => 0,
        }
    }

    pub fn thrusting(self) -> bool {
        matches!(self, Self::Thrust | Self::ThrustLeft | Self::ThrustRight)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Crash {
    Terrain,
    HardLanding,
    Sideways,
    Tilted,
    Spinning,
    Outside,
}

impl Crash {
    pub fn label(self) -> &'static str {
        match self {
            Self::Terrain => "Missed the pad",
            Self::HardLanding => "Hard touchdown",
            Self::Sideways => "Excess sideways speed",
            Self::Tilted => "Tilted touchdown",
            Self::Spinning => "Spinning touchdown",
            Self::Outside => "Left the flight area",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Flying,
    Landed,
    Crashed(Crash),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LandingScore {
    pub base: i32,
    pub fuel: i32,
    pub center: i32,
    pub softness: i32,
}

impl LandingScore {
    pub fn total(self) -> i32 {
        self.base + self.fuel + self.center + self.softness
    }
}

/// All policy inputs. Coordinates are arcade units from the top left; (x,y)
/// is the midpoint between the feet. Positive velocities point right and down.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Observation {
    pub x: i32,
    pub y: i32,
    pub vx: i32,
    pub vy: i32,
    pub angle: i32,
    pub spin: i32,
    pub pad_left: i32,
    pub pad_right: i32,
    pub pad_y: i32,
    pub gravity: i32,
    pub fuel: i32,
    pub turn_fuel: i32,
    pub mass: i32,
    pub ground_clearance: i32,
    pub ahead_clearance: i32,
    pub ridge_clearance: i32,
    pub ridge_distance: i32,
    pub score: i32,
    pub tick: u32,
    pub outcome: Outcome,
}

// SplitMix64 provides a stable seed mapping without a platform RNG.
struct LayoutRng(u64);

impl LayoutRng {
    fn between(&mut self, low: i32, high: i32) -> i32 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        low + ((value ^ (value >> 31)) % (high - low + 1) as u64) as i32
    }
}

#[derive(Clone, Debug)]
pub struct Game {
    course: Course,
    family: LayoutFamily,
    seed: u64,
    terrain: Vec<(i32, i32)>,
    terrain_top: i32,
    pad_left: i32,
    pad_right: i32,
    pad_y: i32,
    x: i32,
    y: i32,
    vx: i32,
    vy: i32,
    angle: i32, // 1/3600 degree, signed around upright
    spin: i32,  // 1/60 degree per second
    fuel_ticks: i32,
    turn_ticks: i32,
    tick: u32,
    landing_score: Option<LandingScore>,
    outcome: Outcome,
}

impl Game {
    pub fn new(course: Course, seed: u64) -> Self {
        Self::with_family(course, seed, LayoutFamily::Development)
    }

    pub fn with_family(course: Course, seed: u64, family: LayoutFamily) -> Self {
        let domain = match family {
            LayoutFamily::Development => 0,
            LayoutFamily::Validation => 0xea15_26b9_0b47_382d,
            LayoutFamily::Holdout => 0x6ec8_aa92_8ac0_0dc4,
        };
        let mut rng = LayoutRng(seed ^ domain);
        let (half_pad, pad_y, relief): (i32, i32, &[(i32, i32)]) = match course {
            // Knots run from the pad lip to the world edge. X is in thousandths
            // of that side's span; the second coordinate is height above pad.
            Course::TrainingFlats => (
                84,
                485,
                &[
                    (95, 3),
                    (210, 13),
                    (300, 8),
                    (425, 29),
                    (540, 36),
                    (655, 18),
                    (770, 21),
                    (865, 7),
                    (1000, 24),
                ],
            ),
            Course::CraterRim => (
                52,
                514,
                &[
                    (85, 11),
                    (185, 45),
                    (255, 108),
                    (335, 128),
                    (445, 81),
                    (555, 32),
                    (665, 28),
                    (760, 66),
                    (870, 93),
                    (1000, 53),
                ],
            ),
            Course::NeedleValley => (
                30,
                536,
                &[
                    (70, 14),
                    (135, 64),
                    (220, 190),
                    (275, 123),
                    (335, 236),
                    (395, 140),
                    (465, 78),
                    (590, 142),
                    (680, 105),
                    (780, 201),
                    (845, 122),
                    (1000, 88),
                ],
            ),
            Course::SwitchbackBasin => (
                16,
                524,
                &[
                    (68, 26),
                    (135, 116),
                    (215, 130),
                    (278, 344),
                    (360, 368),
                    (420, 212),
                    (500, 194),
                    (568, 247),
                    (662, 242),
                    (735, 140),
                    (836, 131),
                    (1000, 76),
                ],
            ),
        };
        let mirror = rng.between(0, 1) == 1;
        let orient = |x| if mirror { WORLD_WIDTH - x } else { x };
        let center = orient(rng.between(600, 747));
        let pad_left = center - half_pad;
        let pad_right = center + half_pad;
        let pad_y = pad_y + rng.between(-9, 9);
        let mut terrain = Vec::with_capacity(relief.len() * 2 + 2);
        // Independent small variations keep each silhouette recognizable.
        for (edge, end) in [(pad_left, 0), (pad_right, WORLD_WIDTH)] {
            terrain.push((edge, pad_y));
            for &(fraction, height) in relief {
                let fraction = if fraction == 1000 {
                    fraction
                } else {
                    fraction + rng.between(-14, 14)
                };
                let height = height * rng.between(82, 115) / 100;
                terrain.push((edge + (end - edge) * fraction / 1000, pad_y - height));
            }
        }
        terrain.sort_unstable_by_key(|&(x, _)| x);
        if family != LayoutFamily::Development {
            terrain = family_terrain(&terrain, pad_left, pad_right, family);
        }
        let terrain_top = terrain.iter().map(|&(_, y)| y).min().unwrap_or(pad_y);
        let (angle, spin, drift) = match course {
            Course::TrainingFlats => (0, 0, rng.between(8, 14)),
            Course::CraterRim => (rng.between(-9, 9), rng.between(-8, 8), rng.between(14, 24)),
            Course::NeedleValley => (
                rng.between(-20, 20),
                rng.between(-16, 16),
                rng.between(20, 34),
            ),
            Course::SwitchbackBasin => (
                rng.between(-28, 28),
                rng.between(-22, 22),
                rng.between(-18, 54),
            ),
        };
        let (start_x, start_y) = match (family, course) {
            (LayoutFamily::Development, Course::SwitchbackBasin) => {
                (rng.between(175, 325), rng.between(78, 131))
            }
            (LayoutFamily::Development, _) => (rng.between(183, 310), rng.between(92, 129)),
            (LayoutFamily::Validation, _) => (rng.between(205, 334), rng.between(77, 120)),
            (LayoutFamily::Holdout, _) => (rng.between(165, 302), rng.between(97, 137)),
        };
        let x = orient(start_x);
        let y = start_y.min(surface_at(&terrain, x) - 40);
        Self {
            course,
            family,
            seed,
            terrain,
            terrain_top,
            pad_left,
            pad_right,
            pad_y,
            x: x * UNIT,
            y: y * UNIT,
            vx: (if mirror { -1 } else { 1 }) * drift * RATE,
            vy: rng.between(5, 13) * RATE,
            angle: angle * UNIT,
            spin: spin * RATE,
            fuel_ticks: course.main_capacity(),
            turn_ticks: course.turn_capacity(),
            tick: 0,
            landing_score: None,
            outcome: Outcome::Flying,
        }
    }

    pub fn course(&self) -> Course {
        self.course
    }
    pub fn family(&self) -> LayoutFamily {
        self.family
    }
    pub fn seed(&self) -> u64 {
        self.seed
    }
    pub fn terrain(&self) -> &[(i32, i32)] {
        &self.terrain
    }

    pub fn restart(&mut self) {
        *self = Self::with_family(self.course, self.seed, self.family);
    }

    pub fn landing_score(&self) -> Option<LandingScore> {
        self.landing_score
    }

    pub fn observe(&self) -> Observation {
        // A speed just over the limit must also read over the limit on the HUD.
        let x = (self.x / UNIT).clamp(0, WORLD_WIDTH);
        let y = self.y / UNIT;
        let target = (self.pad_left + self.pad_right) / 2;
        let near = x + (target - x).clamp(-100, 100);
        let ground = surface_at(&self.terrain, x);
        let mut near_top = ground.min(surface_at(&self.terrain, near));
        let mut ridge = (ground, 0);
        let first = self.terrain.partition_point(|&(px, _)| px < target.min(x));
        for &(px, py) in &self.terrain[first..] {
            if px > target.max(x) {
                break;
            }
            let distance = (px - x).abs();
            if distance <= 100 {
                near_top = near_top.min(py);
            }
            ridge = ridge.min((py, distance));
        }
        ridge = ridge.min((self.pad_y, (target - x).abs()));
        Observation {
            x: self.x / UNIT,
            y: self.y / UNIT,
            vx: whole_units(self.vx),
            vy: whole_units(self.vy),
            angle: whole_degrees(self.angle),
            spin: whole_units(self.spin),
            pad_left: self.pad_left,
            pad_right: self.pad_right,
            pad_y: self.pad_y,
            gravity: self.course.gravity(),
            fuel: self.display_fuel(),
            turn_fuel: self.display_turn_fuel(),
            mass: self.mass(),
            ground_clearance: ground - y,
            ahead_clearance: near_top - y,
            ridge_clearance: ridge.0 - y,
            ridge_distance: ridge.1,
            score: self.landing_score().map_or(0, LandingScore::total),
            tick: self.tick,
            outcome: self.outcome,
        }
    }

    fn display_fuel(&self) -> i32 {
        fuel_percent(self.fuel_ticks, self.course.main_capacity())
    }

    fn display_turn_fuel(&self) -> i32 {
        fuel_percent(self.turn_ticks, self.course.turn_capacity())
    }

    fn mass(&self) -> i32 {
        DRY_MASS + 2 * self.fuel_ticks + self.turn_ticks
    }

    /// Advance one tick. The returned action describes jets that actually fired.
    pub fn step(&mut self, action: Action) -> Action {
        if self.outcome != Outcome::Flying {
            return Action::Coast;
        }
        let rotation = if self.turn_ticks > 0 {
            action.rotation()
        } else {
            0
        };
        let thrust = action.thrusting() && self.fuel_ticks > 0;
        let fired = Action::from_input(rotation < 0, rotation > 0, thrust);
        let mass = self.mass();
        if rotation != 0 {
            self.turn_ticks -= 1;
            let delta = rotation * turn_authority(mass);
            // The last counter-pulse arrests the remaining spin. Holding the
            // button for the next tick starts rotation in the opposite direction.
            self.spin = if self.spin.signum() == -rotation && delta.abs() >= self.spin.abs() {
                0
            } else {
                (self.spin + delta).clamp(-MAX_SPIN * RATE, MAX_SPIN * RATE)
            };
        }
        self.angle = (self.angle + self.spin + 180 * UNIT).rem_euclid(360 * UNIT) - 180 * UNIT;
        let (ax, ay) = if thrust {
            self.fuel_ticks -= 1;
            engine_accel(whole_degrees(self.angle), main_authority(mass))
        } else {
            (0, 0)
        };
        self.vx += ax;
        self.vy += self.course.gravity() + ay;
        self.x += self.vx;
        self.y += self.vy;
        self.tick += 1;

        if self.x < 0 || self.x > WORLD_WIDTH * UNIT || self.y < 0 {
            self.outcome = Outcome::Crashed(Crash::Outside);
            return fired;
        }
        if self.y + 32 * UNIT < self.terrain_top * UNIT {
            return fired;
        }
        let (ground, left, right) = self.contact_height();
        if self.y < ground {
            return fired;
        }
        self.y = ground;
        self.outcome = if left < self.pad_left * UNIT || right > self.pad_right * UNIT {
            Outcome::Crashed(Crash::Terrain)
        } else if self.vy > SAFE_VY * RATE {
            Outcome::Crashed(Crash::HardLanding)
        } else if self.vx.abs() > SAFE_VX * RATE {
            Outcome::Crashed(Crash::Sideways)
        } else if self.angle.abs() > SAFE_ANGLE * UNIT {
            Outcome::Crashed(Crash::Tilted)
        } else if self.spin.abs() > SAFE_SPIN * RATE {
            Outcome::Crashed(Crash::Spinning)
        } else {
            self.landing_score = Some(self.touchdown_points());
            Outcome::Landed
        };
        fired
    }

    fn touchdown_points(&self) -> LandingScore {
        fn quality(value: i32, limit: i32, points: i32) -> i32 {
            (limit - value.abs()).max(0) * points / limit
        }
        let midpoint = (self.pad_left + self.pad_right) * UNIT / 2;
        let usable_half_width = (self.pad_right - self.pad_left - 2 * LEG_HALF_WIDTH) * UNIT / 2;
        LandingScore {
            base: self.course.landing_bonus(),
            fuel: 7 * self.display_fuel() + 3 * self.display_turn_fuel(),
            center: quality(self.x - midpoint, usable_half_width, 600),
            softness: quality(self.vy, SAFE_VY * RATE, 400)
                + quality(self.vx, SAFE_VX * RATE, 200)
                + quality(self.angle, SAFE_ANGLE * UNIT, 100)
                + quality(self.spin, SAFE_SPIN * RATE, 100),
        }
    }

    /// Lowest allowed skid-midpoint position at this attitude. The clearance
    /// between any hull edge and terrain segment is linear over their overlap.
    fn contact_height(&self) -> (i32, i32, i32) {
        const HULL: [(i32, i32); 7] = [
            (-LEG_HALF_WIDTH, 0),
            (LEG_HALF_WIDTH, 0),
            (10, -17),
            (5, -28),
            (-5, -28),
            (-10, -17),
            (-LEG_HALF_WIDTH, 0),
        ];
        let angle = whole_degrees(self.angle);
        let sin = sine(angle);
        let cos = sine(angle + 90);
        let hull = HULL.map(|(x, y)| {
            (
                self.x + (x * cos - y * sin) * UNIT / TRIG_SCALE,
                (x * sin + y * cos) * UNIT / TRIG_SCALE,
            )
        });
        let mut limit = i32::MAX;
        for edge in hull.windows(2) {
            let (a, b) = if edge[0].0 < edge[1].0 {
                (edge[0], edge[1])
            } else {
                (edge[1], edge[0])
            };
            let first = self
                .terrain
                .partition_point(|&(x, _)| x * UNIT < a.0)
                .saturating_sub(1);
            for segment in self.terrain[first..].windows(2) {
                let p = (segment[0].0 * UNIT, segment[0].1 * UNIT);
                let q = (segment[1].0 * UNIT, segment[1].1 * UNIT);
                if p.0 > b.0 {
                    break;
                }
                let from = a.0.max(p.0);
                let to = b.0.min(q.0);
                if from <= to {
                    for x in [from, to] {
                        limit = limit.min(height_at(x, p, q) - height_at(x, a, b));
                    }
                }
            }
        }
        (limit, hull[0].0.min(hull[1].0), hull[0].0.max(hull[1].0))
    }
}

fn whole_units(v: i32) -> i32 {
    v.signum() * ((v.abs() + RATE - 1) / RATE)
}

fn whole_degrees(angle: i32) -> i32 {
    angle.signum() * ((angle.abs() + UNIT - 1) / UNIT)
}

fn fuel_percent(ticks: i32, capacity: i32) -> i32 {
    (ticks * FUEL_MAX + capacity - 1) / capacity
}

fn height_at(x: i32, a: (i32, i32), b: (i32, i32)) -> i32 {
    if a.0 == b.0 {
        return a.1.max(b.1);
    }
    a.1 + (i64::from(x - a.0) * i64::from(b.1 - a.1) / i64::from(b.0 - a.0)) as i32
}

fn surface_at(terrain: &[(i32, i32)], x: i32) -> i32 {
    let right = terrain
        .partition_point(|&(px, _)| px < x)
        .clamp(1, terrain.len() - 1);
    height_at(x, terrain[right - 1], terrain[right])
}

// Starting geometry, launch ranges and seed domains all differ by family.
// Validation has cut-in terraces. The reserved family has paired knolls with
// intervening saddles. The landing pad remains a single straight segment.
fn family_terrain(
    terrain: &[(i32, i32)],
    pad_left: i32,
    pad_right: i32,
    family: LayoutFamily,
) -> Vec<(i32, i32)> {
    let mut shaped = Vec::with_capacity(terrain.len() * 2);
    for (index, edge) in terrain.windows(2).enumerate() {
        let (a, b) = (edge[0], edge[1]);
        shaped.push(a);
        let width = b.0 - a.0;
        if (a.0, b.0) == (pad_left, pad_right) || width < 12 {
            continue;
        }
        match family {
            LayoutFamily::Validation if index % 2 == 0 => {
                // A short ledge at the higher endpoint's elevation.
                shaped.push((a.0 + width / 2, a.1.min(b.1)));
            }
            LayoutFamily::Holdout if index % 3 == 1 => {
                let relief = 5 + (a.1 - b.1).abs() / 4;
                for (numerator, rise) in [(1, relief), (2, 0), (3, relief)] {
                    let x = a.0 + numerator * width / 4;
                    shaped.push((x, height_at(x, a, b) - rise));
                }
            }
            _ => {}
        }
    }
    shaped.push(terrain[terrain.len() - 1]);
    shaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visible_clearances_cover_the_route_in_either_direction() {
        for mirrored in [false, true] {
            let orient = |x| if mirrored { WORLD_WIDTH - x } else { x };
            let mut game = Game::new(Course::SwitchbackBasin, 1);
            game.terrain = [
                (0, 400),
                (100, 400),
                (140, 300),
                (180, 300),
                (230, 375),
                (350, 200),
                (500, 480),
                (600, 480),
                (1000, 440),
            ]
            .map(|(x, y)| (orient(x), y))
            .to_vec();
            game.terrain.sort_unstable();
            game.x = orient(100) * UNIT;
            game.y = 100 * UNIT;
            game.pad_left = orient(500).min(orient(600));
            game.pad_right = orient(500).max(orient(600));
            game.pad_y = 480;
            let o = game.observe();
            assert_eq!(
                (
                    o.ground_clearance,
                    o.ahead_clearance,
                    o.ridge_clearance,
                    o.ridge_distance
                ),
                (300, 200, 100, 250)
            );
        }
    }

    #[test]
    fn development_and_validation_use_distinct_repeatable_landforms() {
        for course in Course::ALL {
            let dev = Game::new(course, 42);
            let mut val = Game::with_family(course, 42, LayoutFamily::Validation);
            assert!(val.terrain.len() > dev.terrain.len());
            assert!(val.terrain.windows(2).all(|s| s[0].0 < s[1].0));
            assert!(
                val.terrain
                    .windows(2)
                    .any(|s| s == [(val.pad_left, val.pad_y), (val.pad_right, val.pad_y)])
            );
            let observation = val.observe();
            val.step(Action::ThrustLeft);
            val.restart();
            assert_eq!(val.observe(), observation);
            assert_eq!(val.family(), LayoutFamily::Validation);
        }
        assert_eq!(
            LayoutFamily::parse("development"),
            Some(LayoutFamily::Development)
        );
        assert_eq!(LayoutFamily::Validation.slug(), "validation");
        assert_eq!(LayoutFamily::parse("other"), None);
    }

    #[test]
    fn rotating_without_thrust_preserves_drift_and_fuel() {
        let mut idle = Game::new(Course::TrainingFlats, 9);
        let mut rotating = idle.clone();
        let initial = idle.observe();
        for _ in 0..RATE {
            idle.step(Action::Coast);
            rotating.step(Action::RotateRight);
        }
        assert_eq!(idle.observe().vx, initial.vx);
        assert_eq!(idle.observe().vy, initial.vy + initial.gravity);
        assert_eq!(
            (rotating.x, rotating.y, rotating.vx, rotating.vy),
            (idle.x, idle.y, idle.vx, idle.vy)
        );
        assert_eq!(rotating.observe().fuel, FUEL_MAX);
        assert_eq!(rotating.spin, MAX_SPIN * RATE);
        let held_angle = rotating.angle;
        rotating.step(Action::Coast);
        assert_eq!(rotating.spin, MAX_SPIN * RATE);
        assert_eq!(rotating.angle, held_angle + MAX_SPIN * RATE);
        for _ in 0..RATE {
            if rotating.spin == 0 {
                break;
            }
            rotating.step(Action::RotateLeft);
        }
        assert_eq!(rotating.spin, 0);
        let stopped = rotating.angle;
        rotating.step(Action::Coast);
        assert_eq!(rotating.angle, stopped);
        rotating.angle = 179 * UNIT;
        rotating.spin = UNIT;
        rotating.step(Action::Coast);
        assert_eq!(rotating.observe().angle, -180);
    }

    #[test]
    fn burns_follow_the_nose_and_require_fuel() {
        let power = main_authority(Game::new(Course::TrainingFlats, 0).mass());
        for (angle, accel) in [
            (0, (0, -power)),
            (90, (power, 0)),
            (-90, (-power, 0)),
            (-180, (0, power)),
            (30, (power / 2, -887 * power / TRIG_SCALE)),
        ] {
            let mut game = Game::new(Course::TrainingFlats, 0);
            game.angle = angle * UNIT;
            let mut coast = game.clone();
            coast.step(Action::Coast);
            game.step(Action::Thrust);
            assert_eq!((game.vx - coast.vx, game.vy - coast.vy), accel);
            assert_eq!(game.fuel_ticks, coast.fuel_ticks - 1);
            game.fuel_ticks = 0;
            coast = game.clone();
            coast.step(Action::Coast);
            game.step(Action::Thrust);
            assert_eq!(game.observe(), coast.observe());
        }
        let mut game = Game::new(Course::CraterRim, 1);
        let power = main_authority(game.mass());
        game.angle = 90 * UNIT - turn_authority(game.mass());
        game.spin = 0;
        let initial_vx = game.vx;
        game.step(Action::from_input(false, true, true));
        assert_eq!(game.angle, 90 * UNIT);
        assert_eq!(game.vx - initial_vx, power);
        assert_eq!(Action::from_input(true, true, true), Action::Thrust);
    }

    #[test]
    fn independent_tanks_deliver_the_final_pulse_and_reset_in_full() {
        let mut game = Game::new(Course::TrainingFlats, 9);
        let initial = game.observe();
        game.spin = MAX_SPIN * RATE;
        game.turn_ticks = 1;
        game.fuel_ticks = 2;
        assert_eq!(game.step(Action::ThrustRight), Action::ThrustRight);
        assert_eq!((game.turn_ticks, game.fuel_ticks), (0, 1));
        assert_eq!(game.spin, MAX_SPIN * RATE);
        let angle = game.angle;
        assert_eq!(game.step(Action::ThrustLeft), Action::Thrust);
        assert_eq!(game.spin, MAX_SPIN * RATE);
        assert_eq!(game.angle, angle + MAX_SPIN * RATE);
        assert_eq!(game.step(Action::ThrustLeft), Action::Coast);
        game.turn_ticks = 1;
        assert_eq!(
            game.step(Action::from_input(true, true, true)),
            Action::Coast
        );
        assert_eq!(game.step(Action::ThrustLeft), Action::RotateLeft);
        assert_eq!(game.turn_ticks, 0);
        assert!(game.spin < MAX_SPIN * RATE);
        game.restart();
        assert_eq!(game.observe(), initial);
        assert_eq!(
            (game.turn_ticks, game.fuel_ticks),
            (game.course.turn_capacity(), game.course.main_capacity())
        );
        game.outcome = Outcome::Landed;
        assert_eq!(game.step(Action::ThrustLeft), Action::Coast);
        assert_eq!(game.mass(), initial.mass);
    }

    #[test]
    fn lighter_hulls_accelerate_and_turn_faster_but_coast_identically() {
        let full = Game::new(Course::TrainingFlats, 9);
        for remove_main in [false, true] {
            let mut light = full.clone();
            if remove_main {
                light.fuel_ticks /= 2
            } else {
                light.turn_ticks /= 2
            }
            let mut heavy = full.clone();
            let coast_mass = light.mass();
            light.step(Action::Coast);
            heavy.step(Action::Coast);
            assert_eq!(
                (light.y, light.vy, light.spin),
                (heavy.y, heavy.vy, heavy.spin)
            );
            assert_eq!(light.mass(), coast_mass);
            light.step(Action::ThrustRight);
            heavy.step(Action::ThrustRight);
            assert!(light.vy < heavy.vy && light.spin > heavy.spin);
            assert_eq!(light.mass(), coast_mass - 3);
        }
    }

    #[test]
    fn fast_descent_needs_more_braking_room_and_mass_changes_the_distance() {
        fn braking_distance(vy: i32, half_load: bool) -> i32 {
            let mut game = Game::new(Course::NeedleValley, 9);
            if half_load {
                game.fuel_ticks /= 2;
                game.turn_ticks /= 2;
            }
            game.angle = 0;
            game.spin = 0;
            game.vy = vy * RATE;
            let initial = game.y;
            let mut lowest = game.y;
            while game.vy > 0 {
                assert_eq!(game.step(Action::Thrust), Action::Thrust);
                lowest = lowest.max(game.y);
            }
            lowest - initial
        }
        let full_slow = braking_distance(40, false);
        let full_fast = braking_distance(80, false);
        let light_slow = braking_distance(40, true);
        let light_fast = braking_distance(80, true);
        assert!(full_slow > light_slow && full_fast > light_fast);
        // Doubling arrival speed needs almost four times the space at either
        // starting load. Propellant burn increases authority during the stop.
        for (slow, fast) in [(full_slow, full_fast), (light_slow, light_fast)] {
            assert!(fast * 10 > slow * 36 && fast * 10 < slow * 42);
        }
        eprintln!(
            "Needle braking at 40/80, full {:.2}/{:.2}, half {:.2}/{:.2}",
            full_slow as f64 / UNIT as f64,
            full_fast as f64 / UNIT as f64,
            light_slow as f64 / UNIT as f64,
            light_fast as f64 / UNIT as f64
        );
    }

    // Position the feet exactly at the requested post-step approach conditions.
    fn contact(x_offset: i32, vx: i32, vy: i32, fuel_ticks: i32) -> Game {
        contact_at_angle(x_offset, vx, vy, fuel_ticks, 0)
    }

    fn contact_at_angle(x_offset: i32, vx: i32, vy: i32, fuel_ticks: i32, angle: i32) -> Game {
        contact_at_spin(x_offset, vx, vy, fuel_ticks, angle * RATE, 0)
    }

    fn contact_at_spin(
        x_offset: i32,
        vx: i32,
        vy: i32,
        fuel_ticks: i32,
        angle: i32,
        spin: i32,
    ) -> Game {
        let mut game = Game::new(Course::TrainingFlats, 0);
        game.angle = (angle - spin) * RATE;
        game.spin = spin * RATE;
        game.x = (game.pad_left + LEG_HALF_WIDTH) * UNIT + x_offset - vx;
        game.y = game.pad_y * UNIT - vy;
        game.vx = vx;
        game.vy = vy - game.course.gravity();
        game.fuel_ticks = fuel_ticks;
        game.step(Action::Coast);
        game
    }

    #[test]
    fn landing_requires_the_whole_footprint_and_checks_precise_speed_limits() {
        assert_eq!(
            contact(0, SAFE_VX * RATE, SAFE_VY * RATE, 4).outcome,
            Outcome::Landed
        );
        assert_eq!(
            contact(-1, 0, SAFE_VY * RATE, 4).outcome,
            Outcome::Crashed(Crash::Terrain)
        );
        let drifting = contact(0, -SAFE_VX * RATE - 1, 15 * RATE, 4).observe();
        assert_eq!(drifting.outcome, Outcome::Crashed(Crash::Sideways));
        assert_eq!(drifting.vx, -SAFE_VX - 1);
        let fast = contact(0, 0, SAFE_VY * RATE + 1, 4).observe();
        assert_eq!(fast.outcome, Outcome::Crashed(Crash::HardLanding));
        assert_eq!(fast.vy, SAFE_VY + 1);
    }

    #[test]
    fn a_peak_between_the_feet_is_still_a_collision() {
        let mut game = Game::new(Course::NeedleValley, 0);
        game.terrain = vec![(0, 500), (95, 500), (100, 400), (105, 500), (1000, 500)];
        game.terrain_top = 400;
        game.x = 100 * UNIT;
        game.y = 400 * UNIT - 1;
        game.vx = 0;
        game.vy = 10 * RATE;
        game.angle = 0;
        game.spin = 0;
        game.step(Action::Coast);
        assert_eq!(game.outcome, Outcome::Crashed(Crash::Terrain));
        assert_eq!(game.observe().y, 400);
    }

    #[test]
    fn touchdown_needs_an_upright_cabin_and_hits_the_rotated_skid() {
        for sign in [-1, 1] {
            let safe = contact_at_angle(20 * UNIT, 0, 18 * RATE, 4, sign * SAFE_ANGLE);
            assert_eq!(safe.outcome, Outcome::Landed);
            assert!(safe.y < safe.pad_y * UNIT);
            let tilted = contact_at_angle(20 * UNIT, 0, 18 * RATE, 4, sign * (SAFE_ANGLE + 1));
            assert_eq!(tilted.outcome, Outcome::Crashed(Crash::Tilted));
            let safe_spin = contact_at_spin(20 * UNIT, 0, 18 * RATE, 4, 0, sign * SAFE_SPIN);
            assert_eq!(safe_spin.outcome, Outcome::Landed);
            let spinning = contact_at_spin(20 * UNIT, 0, 18 * RATE, 4, 0, sign * (SAFE_SPIN + 1));
            assert_eq!(spinning.outcome, Outcome::Crashed(Crash::Spinning));
        }
    }

    #[test]
    fn touchdown_awards_each_component_once_and_only_on_wins() {
        let midpoint_offset = 74 * UNIT;
        let full = Course::TrainingFlats.main_capacity();
        let mut landed = contact(midpoint_offset, 0, 0, full);
        let result = landed.observe();
        let best = landed.landing_score().unwrap();
        assert_eq!(
            best,
            LandingScore {
                base: 500,
                fuel: 1000,
                center: 600,
                softness: 800
            }
        );
        assert_eq!(result.score, 2900);
        assert_eq!(contact(0, 0, 0, full).landing_score().unwrap().center, 0);
        assert_eq!(
            contact(midpoint_offset / 2, 0, 0, full)
                .landing_score()
                .unwrap()
                .center,
            300
        );
        assert_eq!(
            contact(midpoint_offset, 0, 0, full / 2)
                .landing_score()
                .unwrap()
                .fuel,
            650
        );
        for (vx, vy, angle, spin, points_lost) in [
            (0, SAFE_VY, 0, 0, 400),
            (SAFE_VX, 0, 0, 0, 200),
            (0, 0, SAFE_ANGLE, 0, 100),
            (0, 0, 0, SAFE_SPIN, 100),
        ] {
            let game = contact_at_spin(
                midpoint_offset,
                vx * RATE,
                vy * RATE,
                full,
                angle * RATE,
                spin,
            );
            let points = game.landing_score().unwrap();
            assert_eq!(points.softness, 800 - points_lost);
            assert_eq!(points.center, best.center);
        }
        landed.step(Action::ThrustLeft);
        assert_eq!(landed.observe(), result);
        let crash = contact(-UNIT, 0, 10 * RATE, 120);
        assert!(crash.landing_score().is_none());
        assert_eq!(crash.observe().score, 0);
    }

    #[test]
    fn seeded_restart_reproduces_the_layout_and_the_entire_action_trace() {
        let mut game = Game::new(Course::CraterRim, u64::MAX);
        let terrain = game.terrain.clone();
        let play = |game: &mut Game| {
            let mut trace = vec![game.observe()];
            for tick in 0..900 {
                let action = if tick < 65 {
                    Action::RotateLeft
                } else {
                    Action::Coast
                };
                game.step(action);
                trace.push(game.observe());
                if game.outcome != Outcome::Flying {
                    break;
                }
            }
            trace
        };
        let first = play(&mut game);
        assert!(matches!(game.outcome, Outcome::Crashed(_)));
        game.restart();
        assert_eq!(game.terrain, terrain);
        assert_eq!(first, play(&mut game));
        assert_ne!(terrain, Game::new(Course::CraterRim, 1).terrain);
    }
}
