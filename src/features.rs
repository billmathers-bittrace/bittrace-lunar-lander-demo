//! The frozen player and dataset writer share this observation-only encoder.
//! Each call represents one pre-action tick; reset history at a round boundary.
use crate::game::{
    Action, Course, Game, MAX_SPIN, Observation, engine_accel, main_authority, turn_authority,
};
use sha2::{Digest, Sha256};

pub const NAMES: &[&str] = &[
    "dx_pad",
    "altitude",
    "vx",
    "vy",
    "tilt",
    "spin",
    "pad_half",
    "gravity",
    "main_fuel",
    "turn_fuel",
    "mass",
    "main_authority",
    "turn_authority",
    "phase",
    "vx_error",
    "vy_error",
    "side_demand",
    "lift_demand",
    "engine_load",
    "tilt_gap",
    "tilt_gap_abs",
    "rate_gap",
    "rate_gap_abs",
    "spin_abs",
    "safety_height",
    "dx8",
    "dy8",
    "dvx8",
    "dvy8",
    "dtilt8",
    "dspin8",
    "main_burn8",
    "turn_burn8",
    "ground_clearance",
    "ahead_clearance",
    "ridge_clearance",
    "ridge_distance",
    "ridge_stop_margin",
    "ahead_ballistic_margin",
    "vx_error_fast",
    "rate_gap_soft",
    "pulse_margin",
    "pulse_margin_fast",
    "tracking_rate",
    "tracking_rate_abs",
    "tracking_rate_fast",
    "capture_rate",
    "angle_excess",
    "angular_stop_gap",
    "torque_cost",
    "torque_cost_abs",
    "terrain_tilt_gap",
    "ridge_vy_error",
    "score_pulse",
    "score_load",
    "score_rate",
    "score_rate_abs",
    "score_turn_cost",
    "score_angle_gap",
    "score_angle_excess",
    "score_lift_error",
    "score_side_error",
    "score_spin_cost",
    "score_ridge_margin",
];
pub type FeatureRow = [i32; NAMES.len()];

#[derive(Default)]
pub struct History {
    samples: [Option<Observation>; 8],
    next: usize,
}

fn signed_angle(degrees: i32) -> i32 {
    (degrees + 180).rem_euclid(360) - 180
}

/// A feature contract hashes the ordered names and signed outputs over a
/// fixed development-only flight stimulus. Formatting and build paths do
/// not affect it. Prefixes support older, append-only feature bundles.
pub fn contract_prefix_sha256(columns: usize) -> String {
    let mut digest = Sha256::new();
    digest.update(b"bittrace.lander.features.v1\0");
    for name in &NAMES[..columns] {
        digest.update(name.as_bytes());
        digest.update([0]);
    }
    for course in Course::ALL {
        for seed in [0, 73] {
            let mut game = Game::new(course, seed);
            let mut history = History::default();
            for tick in 0..96 {
                let row = history.encode(&game.observe());
                for value in &row[..columns] {
                    digest.update(value.to_le_bytes());
                }
                let phase = tick % 29;
                game.step(Action::from_input(phase < 5, phase >= 19, (tick % 11) < 7));
            }
        }
    }
    format!("{:x}", digest.finalize())
}

pub fn contract_sha256() -> String {
    contract_prefix_sha256(NAMES.len())
}

impl History {
    pub fn encode(&mut self, o: &Observation) -> FeatureRow {
        if self.samples[0].is_none() {
            self.samples.fill(Some(*o));
        }
        let old = self.samples[self.next].unwrap_or(*o);
        self.samples[self.next] = Some(*o);
        self.next = (self.next + 1) % self.samples.len();
        let dx = (o.pad_left + o.pad_right) / 2 - o.x;
        let height = o.pad_y - o.y;
        let pad_half = (o.pad_right - o.pad_left) / 2;
        // Continuous tracking demands in the cabinet's x/y coordinates. The
        // engine load and duty phase stay separate; no button decisions here.
        let vx_error = (dx * 3 / 5).clamp(-80, 80) - o.vx;
        let desired_vy = if dx.abs() > pad_half + 30 {
            ((height - 290) / 2).clamp(0, 40)
        } else {
            (height / 2).clamp(if o.fuel < 12 { 14 } else { 6 }, 90)
        };
        let vy_error = o.vy - desired_vy;
        let power = main_authority(o.mass);
        let side = (2 * vx_error).clamp(-65, 65);
        let lift = (o.gravity + 2 * vy_error).clamp(0, power);
        let side_abs = side.abs();
        let bank = if side_abs > lift {
            90 - 45 * lift / side_abs
        } else if lift > 0 {
            45 * side_abs / lift
        } else {
            0
        };
        let tilt_gap = signed_angle(side.signum() * bank.min((height - 8).clamp(0, 74)) - o.angle);
        let rate_gap = (4 * tilt_gap).clamp(-MAX_SPIN, MAX_SPIN) - o.spin;
        let (ex, ey) = engine_accel(o.angle, power);
        let load = (100 * (side * ex - lift * ey) / power.pow(2)).clamp(0, 150);
        let down = o.vy.max(0);
        let stop_distance = down * down / (2 * (power - o.gravity).max(1));
        let toward_speed = (o.vx * dx.signum()).max(1);
        let lookahead = (o.ridge_distance * 60 / toward_speed).clamp(0, 120);
        let projected_drop = o.vy * lookahead / 60 + o.gravity * lookahead.pow(2) / 7200;
        // Compare available engine acceleration along the coasting nose
        // with the running reference across one eight-tick throttle cycle.
        // Both hypotheses are continuous and available before any button.
        let cruise_over_ridge = if dx.abs() > pad_half + 30 && height - o.ridge_clearance + 16 > 290
        {
            desired_vy.min(((o.ridge_clearance - 16) / 2).clamp(-12, 40))
        } else {
            desired_vy
        };
        let ridge_vy_error = o.vy - cruise_over_ridge;
        let ridge_lift = (o.gravity + 2 * ridge_vy_error).clamp(0, power);
        let fast_side = (2 * ((dx * 3 / 5).clamp(-95, 95) - o.vx)).clamp(-65, 65);
        let (next_x, next_y) = engine_accel(o.angle + o.spin / 60, power);
        let phase_reference = (2 * (o.tick % 8) as i32 + 1) * 100;
        let pulse_margin =
            |s| 1600 * (s * next_x - ridge_lift * next_y) / power.pow(2) - phase_reference;
        // A tighter pad benefits from a longer settling interval. Approximate
        // continuous heading and angular-rate demands independent of actions.
        let speed = (95 - (pad_half - 16) * 10 / 14).clamp(80, 95);
        let gain = (2 + (pad_half - 16) / 14).clamp(2, 4);
        let lateral = (2 * ((dx * 3 / 5).clamp(-speed, speed) - o.vx)).clamp(-65, 65);
        let bank_for = |s: i32| {
            let mag = s.abs();
            let angle = if mag > ridge_lift {
                90 - 45 * ridge_lift / mag
            } else if ridge_lift > 0 {
                45 * mag / ridge_lift
            } else {
                0
            };
            signed_angle(s.signum() * angle.min((height - 8).clamp(0, 74)) - o.angle)
        };
        let terrain_gap = bank_for(lateral);
        let tolerance = if height < 30 {
            1
        } else if o.turn_fuel <= 25 {
            6
        } else {
            3
        };
        let angle_excess = terrain_gap.abs() - tolerance;
        let wanted_rate = |g: i32, error: i32| {
            if error.abs() <= tolerance {
                0
            } else {
                (g * error).clamp(-MAX_SPIN, MAX_SPIN)
            }
        };
        let tracking_rate = wanted_rate(gain, terrain_gap) - o.spin;
        let tracking_fast = wanted_rate(2, bank_for(fast_side)) - o.spin;
        let authority = turn_authority(o.mass);
        let stop_angle = o.spin * o.spin.abs() / (2 * authority);
        let capture_rate = terrain_gap.signum()
            * (2 * authority * terrain_gap.abs()).isqrt().min(MAX_SPIN)
            - o.spin;
        // Compare squared angular-rate costs of the two possible jet pulses
        // against that rate reference. This measures available impulse and
        // counterrotation, without choosing or passing either button.
        let impulse = (authority / 60).max(1);
        let cw = (tracking_rate - impulse).pow(2);
        let ccw = (tracking_rate + impulse).pow(2);
        let torque_cost = ccw - cw;
        // A second landing reference uses the development-selected course
        // constants. Only numeric speed, attitude and clearance references
        // enter this encoder. It never calls a pilot for a button or label.
        let profile = crate::rule::score_profile(o);
        let score_side_error = (dx * 3 / 5).clamp(-profile.speed_limit, profile.speed_limit) - o.vx;
        let score_side = (2 * score_side_error).clamp(-profile.side_limit, profile.side_limit);
        let cruise_margin = height - profile.cruise_height;
        let ridge_margin = o.ridge_clearance - 16;
        let target_descent = if dx.abs() > pad_half + 30 {
            let cruise = (cruise_margin / 2).clamp(0, 40);
            if ridge_margin < cruise_margin {
                cruise.min((ridge_margin / 2).clamp(-12, 40))
            } else {
                cruise
            }
        } else {
            (height / 2).clamp(
                if o.fuel < 12 {
                    14
                } else {
                    profile.approach_speed
                },
                90,
            )
        };
        let score_lift_error = o.vy - target_descent;
        let score_lift = (o.gravity + 2 * score_lift_error).clamp(0, power);
        let side_mag = score_side.abs();
        let score_bank = if side_mag > score_lift {
            90 - 45 * score_lift / side_mag
        } else if score_lift > 0 {
            45 * side_mag / score_lift
        } else {
            0
        };
        let score_gap = signed_angle(
            score_side.signum() * score_bank.min((height - 8).clamp(0, profile.bank_limit))
                - o.angle,
        );
        let quiet_band = if height < 30 {
            1
        } else if o.turn_fuel <= 25 {
            6
        } else {
            profile.deadband
        };
        let score_excess = score_gap.abs() - quiet_band;
        let score_rate = if score_excess > 0 {
            (profile.turn_gain * score_gap).clamp(-MAX_SPIN, MAX_SPIN)
        } else {
            0
        } - o.spin;
        let projection = score_side * next_x - score_lift * next_y;
        let score_load = 100 * projection / power.pow(2);
        let score_pulse = 1600 * projection / power.pow(2) - phase_reference;
        let score_cost = (score_rate + impulse).pow(2) - (score_rate - impulse).pow(2);
        [
            dx,
            height,
            o.vx,
            o.vy,
            o.angle,
            o.spin,
            pad_half,
            o.gravity,
            o.fuel,
            o.turn_fuel,
            o.mass,
            power,
            turn_authority(o.mass),
            (o.tick % 8) as i32,
            vx_error,
            vy_error,
            side,
            lift,
            load,
            tilt_gap,
            tilt_gap.abs(),
            rate_gap,
            rate_gap.abs(),
            o.spin.abs(),
            height - stop_distance,
            o.x - old.x,
            o.y - old.y,
            o.vx - old.vx,
            o.vy - old.vy,
            signed_angle(o.angle - old.angle),
            o.spin - old.spin,
            old.fuel - o.fuel,
            old.turn_fuel - o.turn_fuel,
            o.ground_clearance,
            o.ahead_clearance,
            o.ridge_clearance,
            o.ridge_distance,
            o.ridge_clearance - stop_distance,
            o.ahead_clearance - projected_drop,
            (dx * 3 / 5).clamp(-95, 95) - o.vx,
            (2 * tilt_gap).clamp(-MAX_SPIN, MAX_SPIN) - o.spin,
            pulse_margin(lateral),
            pulse_margin(fast_side),
            tracking_rate,
            tracking_rate.abs(),
            tracking_fast,
            capture_rate,
            angle_excess,
            signed_angle(terrain_gap - stop_angle),
            torque_cost,
            torque_cost.abs(),
            terrain_gap,
            ridge_vy_error,
            score_pulse,
            score_load,
            score_rate,
            score_rate.abs(),
            score_cost,
            score_gap,
            score_excess,
            score_lift_error,
            score_side_error,
            (score_rate.abs() - impulse).pow(2),
            ridge_margin,
        ]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Course, Game};

    #[test]
    fn frozen_contracts_preserve_column_order_and_history_semantics() {
        assert_eq!(
            contract_prefix_sha256(41),
            "145d70465ac5c28fb7d2cdfac55ed4db7fbc492d828eefb840da8ae2d4343468"
        );
        assert_eq!(
            contract_prefix_sha256(53),
            "932501d5c331f085fd4d3b318ed8d08ffc6768c4c721289ce45368e4df259dec"
        );
        assert_eq!(
            contract_sha256(),
            "d8c7a77409c13b68aee930466fcada0cc52ca7a6ca1f77fff70d09331e390b08"
        );
    }

    #[test]
    fn histories_use_eight_past_observations_and_ignore_score() {
        let mut o = Game::new(Course::TrainingFlats, 4).observe();
        let mut history = History::default();
        let dx8 = NAMES.iter().position(|name| *name == "dx8").unwrap();
        let x0 = o.x;
        for t in 0..12 {
            o.tick = t;
            o.x = x0 + t as i32;
            assert_eq!(history.encode(&o)[dx8], (t as i32).min(8));
        }
        let a = History::default().encode(&o);
        o.tick += 8;
        o.score = 9999;
        assert_eq!(a, History::default().encode(&o));
    }
}
