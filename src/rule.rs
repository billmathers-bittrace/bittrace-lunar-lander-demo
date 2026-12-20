//! Hand-written arcade player. It reads exactly one public observation per tick.

use crate::game::{
    Action, MAX_SPIN, Observation, TICKS_PER_SECOND, engine_accel, main_authority, turn_authority,
};

pub fn decide(o: &Observation) -> Action {
    guided(o, 80, 4)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct GuideProfile {
    pub speed_limit: i32,
    pub turn_gain: i32,
    pub cruise_height: i32,
    pub approach_speed: i32,
    pub side_limit: i32,
    pub bank_limit: i32,
    pub deadband: i32,
}

/// Fixed demonstration policy selected by the current game's visible gravity.
pub(crate) fn score_profile(o: &Observation) -> GuideProfile {
    let (speed_limit, turn_gain, cruise_height, approach_speed, side_limit, bank_limit, deadband) =
        match o.gravity {
            28 => (70, 2, 150, 5, 65, 55, 3),
            24 => (50, 2, 220, 6, 60, 45, 4),
            _ => (50, 4, 110, 2, 75, 55, 4),
        };
    GuideProfile {
        speed_limit,
        turn_gain,
        cruise_height,
        approach_speed,
        side_limit,
        bank_limit,
        deadband,
    }
}

pub(crate) fn score_teacher(o: &Observation) -> Action {
    fly_profile(o, score_profile(o))
}

/// Alternate teacher settings generate legal trajectories from the same visible
/// observation. The cabinet's Rule player always uses its fixed settings.
pub(crate) fn guided(o: &Observation, speed_limit: i32, turn_gain: i32) -> Action {
    fly_profile(
        o,
        GuideProfile {
            speed_limit,
            turn_gain,
            cruise_height: 290,
            approach_speed: 6,
            side_limit: 65,
            bank_limit: 74,
            deadband: 3,
        },
    )
}

fn fly_profile(o: &Observation, p: GuideProfile) -> Action {
    let offset = (o.pad_left + o.pad_right) / 2 - o.x;
    // Slow down as the pad approaches. Acceleration is bounded, so the speed
    // cap leaves room to coast and reverse even on the shortest approach.
    let target_vx = (offset * 3 / 5).clamp(-p.speed_limit, p.speed_limit);
    let altitude = o.pad_y - o.y;
    let pad_half = (o.pad_right - o.pad_left) / 2;
    let target_vy = if offset.abs() > pad_half + 30 {
        // Stay above the rim and needles while crossing the course.
        // A taller crest nearer the pad can demand an earlier braking burn.
        const RIDGE_MARGIN: i32 = 16;
        let cruise = ((altitude - p.cruise_height) / 2).clamp(0, 40);
        if altitude - o.ridge_clearance + RIDGE_MARGIN > p.cruise_height {
            cruise.min(((o.ridge_clearance - RIDGE_MARGIN) / 2).clamp(-12, 40))
        } else {
            cruise
        }
    } else {
        let approach_speed = if o.fuel < 12 { 14 } else { p.approach_speed };
        (altitude / 2).clamp(approach_speed, 90)
    };
    // One axis of thrust must provide both sideways correction and lift. Aim
    // towards their resultant, reducing bank close to the pad.
    let ax = (2 * (target_vx - o.vx)).clamp(-p.side_limit, p.side_limit);
    let power = main_authority(o.mass);
    let lift = (o.gravity + 2 * (o.vy - target_vy)).clamp(0, power);
    let side = ax.abs();
    let tilt = if side > lift {
        90 - 45 * lift / side
    } else if lift > 0 {
        45 * side / lift
    } else {
        0
    };
    let target_angle = ax.signum() * tilt.min((altitude - 8).clamp(0, p.bank_limit));
    let turn = (target_angle - o.angle + 180).rem_euclid(360) - 180;
    // Drive the spin towards zero as the desired heading approaches. On
    // release angular momentum persists, so an opposite torque is required.
    // Allow a few degrees of aim error during transfer. An arrested rotation
    // can coast there without spending attitude fuel on alternating pulses.
    let tolerance = if altitude < 30 {
        1
    } else if o.turn_fuel <= 25 {
        6
    } else {
        p.deadband
    };
    let wanted_spin = if turn.abs() <= tolerance {
        0
    } else {
        (turn * p.turn_gain).clamp(-MAX_SPIN, MAX_SPIN)
    };
    let spin_error = wanted_spin - o.spin;
    let spin_step = turn_authority(o.mass) / TICKS_PER_SECOND as i32;
    let needs_turn = spin_error.abs() >= spin_step || (wanted_spin == 0 && o.spin != 0);
    let rotate = if o.turn_fuel > 0 && needs_turn {
        spin_error.signum()
    } else {
        0
    };
    let next_spin = (o.spin + rotate * spin_step).clamp(-MAX_SPIN, MAX_SPIN);
    let (engine_x, engine_y) = engine_accel(o.angle + next_spin / TICKS_PER_SECOND as i32, power);
    // Project the requested acceleration onto the available engine direction.
    // Eight short ticks make a deterministic throttle using the binary button.
    let projection = (ax * engine_x - lift * engine_y).max(0);
    let active_ticks = (8 * projection + power.pow(2) / 2) / power.pow(2);
    let thrust = o.fuel > 0 && (o.tick % 8) < active_ticks as u32;
    Action::from_input(rotate < 0, rotate > 0, thrust)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{Course, Game, Outcome, TICKS_PER_SECOND};

    #[test]
    fn rule_lands_on_every_development_course() {
        for course in Course::ALL {
            let mut wins = 0;
            for seed in 0..100 {
                let mut game = Game::new(course, seed);
                for _ in 0..60 * TICKS_PER_SECOND {
                    let o = game.observe();
                    if o.outcome != Outcome::Flying {
                        break;
                    }
                    game.step(decide(&o));
                }
                let o = game.observe();
                if seed == 0 {
                    assert_eq!(o.outcome, Outcome::Landed, "{course:?} opening layout");
                }
                if game.landing_score().is_some() {
                    wins += 1;
                }
            }
            let required = match course {
                Course::TrainingFlats | Course::CraterRim => 100,
                Course::NeedleValley => 75,
                Course::SwitchbackBasin => 45,
            };
            assert!(wins >= required, "{course:?}: {wins}/100");
        }
    }
}
