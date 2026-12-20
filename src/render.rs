use crate::desktop::{Mode, View};
use crate::game::{
    Action, Course, Game, LEG_HALF_WIDTH, LandingScore, Outcome, SAFE_ANGLE, SAFE_SPIN, SAFE_VX,
    SAFE_VY,
};

pub const WIDTH: usize = 1024;
pub const HEIGHT: usize = 720;

// The framebuffer is ordinary sRGB, including the soft halo around the brightest lines.
const BLACK: u32 = 0x020805;
const GLASS: u32 = 0x030b08;
const PANEL: u32 = 0x07150e;
const UNDER: u32 = 0x091910;
const MESH: u32 = 0x143321;
const EDGE: u32 = 0x24523b;
const MUTED: u32 = 0x699780;
const GREEN: u32 = 0x68e897;
const BRIGHT: u32 = 0xbcffd1;
const LIME: u32 = 0xb8ff7a;
const JET: u32 = 0x94f9c7;

type Pt = (i32, i32);

const FULL_CLIP: [i32; 4] = [0, 0, WIDTH as i32, HEIGHT as i32];
struct Screen<'a> {
    pixels: &'a mut [u32],
    clip: [i32; 4],
}

impl Screen<'_> {
    fn dot(&mut self, (x, y): Pt, color: u32) {
        let [left, top, right, bottom] = self.clip;
        if x >= left && y >= top && x < right && y < bottom {
            self.pixels[y as usize * WIDTH + x as usize] = color;
        }
    }

    fn rect(&mut self, (x, y): Pt, w: i32, h: i32, color: u32) {
        let [left, top, right, bottom] = self.clip;
        let start = x.clamp(left, right) as usize;
        let end = (x + w).clamp(left, right) as usize;
        if end <= start {
            return;
        }
        for row in y.max(top)..(y + h).min(bottom) {
            let i = row as usize * WIDTH;
            self.pixels[i + start..i + end].fill(color);
        }
    }

    fn line(&mut self, (mut x, mut y): Pt, (x2, y2): Pt, color: u32) {
        let dx = (x2 - x).abs();
        let dy = -(y2 - y).abs();
        let sx = if x < x2 { 1 } else { -1 };
        let sy = if y < y2 { 1 } else { -1 };
        let mut err = dx + dy;
        loop {
            self.dot((x, y), color);
            if x == x2 && y == y2 {
                break;
            }
            let e2 = 2 * err;
            if e2 >= dy {
                err += dy;
                x += sx;
            }
            if e2 <= dx {
                err += dx;
                y += sy;
            }
        }
    }

    fn path(&mut self, points: &[Pt], color: u32) {
        for pair in points.windows(2) {
            self.line(pair[0], pair[1], color);
        }
    }

    fn lit(&mut self, (x, y): Pt, (xx, yy): Pt, color: u32) {
        let d = if (xx - x).abs() > (yy - y).abs() {
            (0, 1)
        } else {
            (1, 0)
        };
        self.line((x - d.0, y - d.1), (xx - d.0, yy - d.1), EDGE);
        self.line((x + d.0, y + d.1), (xx + d.0, yy + d.1), EDGE);
        self.line((x, y), (xx, yy), color);
    }

    fn frame(&mut self, (x, y): Pt, w: i32, h: i32, color: u32) {
        self.path(
            &[
                (x, y),
                (x + w - 1, y),
                (x + w - 1, y + h - 1),
                (x, y + h - 1),
                (x, y),
            ],
            color,
        );
    }

    fn text(&mut self, at: Pt, value: &str, scale: i32, spacing: i32, color: u32) {
        // Small instruments use a 7x9 cell, large numerals use integer multiples
        // of the native glyph. Distribute extra strokes symmetrically.
        let (width, height) = if scale == 1 {
            (7, 9)
        } else {
            (5 * scale, 7 * scale)
        };
        let edge = |i: i32, size: i32, count: i32| (i * size + count / 2) / count;
        let mut x = at.0;
        for ch in value.chars() {
            for (row, bits) in glyph(ch).into_iter().enumerate() {
                let top = edge(row as i32, height, 7);
                let bottom = edge(row as i32 + 1, height, 7);
                for col in 0..5 {
                    if bits & (16 >> col) != 0 {
                        let left = edge(col, width, 5);
                        self.rect(
                            (x + left, at.1 + top),
                            edge(col + 1, width, 5) - left,
                            bottom - top,
                            color,
                        );
                    }
                }
            }
            x += width + spacing;
        }
    }
}

// Hand-cut five-column capitals. No operating-system fonts or rendering calls.
fn glyph(c: char) -> [u8; 7] {
    match c.to_ascii_uppercase() {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [15, 16, 16, 16, 16, 16, 15],
        'D' => [28, 18, 17, 17, 17, 18, 28],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'G' => [15, 16, 16, 19, 17, 17, 15],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [31, 4, 4, 4, 4, 4, 31],
        'J' => [7, 2, 2, 2, 2, 18, 12],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'M' => [17, 27, 21, 21, 17, 17, 17],
        'N' => [17, 25, 25, 21, 19, 19, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'Q' => [14, 17, 17, 17, 21, 18, 13],
        'R' => [30, 17, 17, 30, 20, 18, 17],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 27, 17],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        'Z' => [31, 1, 2, 4, 8, 16, 31],
        '0' => [14, 17, 19, 21, 25, 17, 14],
        '1' => [4, 12, 4, 4, 4, 4, 14],
        '2' => [14, 17, 1, 2, 4, 8, 31],
        '3' => [30, 1, 1, 14, 1, 1, 30],
        '4' => [2, 6, 10, 18, 31, 2, 2],
        '5' => [31, 16, 16, 30, 1, 1, 30],
        '6' => [14, 16, 16, 30, 17, 17, 14],
        '7' => [31, 1, 2, 2, 4, 8, 8],
        '8' => [14, 17, 17, 14, 17, 17, 14],
        '9' => [14, 17, 17, 15, 1, 1, 14],
        '-' => [0, 0, 0, 31, 0, 0, 0],
        '+' => [0, 4, 4, 31, 4, 4, 0],
        '/' => [1, 1, 2, 4, 8, 16, 16],
        '.' => [0, 0, 0, 0, 0, 6, 6],
        ':' => [0, 4, 4, 0, 4, 4, 0],
        '%' => [25, 26, 2, 4, 8, 11, 19],
        '!' => [4, 4, 4, 4, 4, 0, 4],
        '�' => [12, 18, 12, 0, 0, 0, 0],
        '�' => [12, 2, 4, 8, 14, 0, 0],
        '(' => [2, 4, 8, 8, 8, 4, 2],
        ')' => [8, 4, 2, 2, 2, 4, 8],
        _ => [0; 7],
    }
}

const FIELD_L: i32 = 25;
const FIELD_R: i32 = 998;
const FIELD_T: i32 = 88;
const FIELD_B: i32 = 555;
fn wx(v: i32) -> i32 {
    FIELD_L + 1 + v * (FIELD_R - FIELD_L - 2) / 1000
}
fn wy(v: i32) -> i32 {
    FIELD_T + 2 + v * (FIELD_B - FIELD_T - 4) / 600
}

pub fn render(pixels: &mut [u32], view: &View<'_>) {
    assert_eq!(pixels.len(), WIDTH * HEIGHT);
    let mut s = Screen {
        pixels,
        clip: FULL_CLIP,
    };
    s.pixels.fill(BLACK);
    header(&mut s, view.game, view.demo);
    flight_display(&mut s, view);
    instruments(&mut s, view);
    controls(&mut s, view.demo);
}

// An asymmetric scope trace forms the cabinet emblem.
fn header(s: &mut Screen<'_>, game: &Game, demo: bool) {
    let mark = [
        (26, 27),
        (39, 15),
        (65, 15),
        (65, 50),
        (52, 63),
        (26, 63),
        (26, 27),
    ];
    s.path(&mark, EDGE);
    s.path(
        &[(32, 50), (43, 39), (50, 39), (58, 29), (47, 29), (37, 39)],
        GREEN,
    );
    s.path(&[(33, 55), (48, 55), (59, 44), (51, 44), (41, 52)], MUTED);
    s.text((80, 14), "BITTRACE", 2, 4, GREEN);
    // Wide angular single-line logotype, drawn separately from the instrument lettering.
    let letters: &[&[&[Pt]]] = &[
        &[&[(0, 0), (0, 12), (8, 12)]],
        &[&[(0, 0), (0, 10), (2, 12), (6, 12), (8, 10), (8, 0)]],
        &[&[(0, 12), (0, 0), (8, 12), (8, 0)]],
        &[
            &[(0, 12), (0, 3), (3, 0), (6, 0), (8, 3), (8, 12)],
            &[(0, 7), (8, 7)],
        ],
        &[
            &[(0, 12), (0, 0), (6, 0), (8, 2), (8, 5), (6, 7), (0, 7)],
            &[(4, 7), (8, 12)],
        ],
        &[],
        &[&[(0, 0), (0, 12), (8, 12)]],
        &[
            &[(0, 12), (0, 3), (3, 0), (6, 0), (8, 3), (8, 12)],
            &[(0, 7), (8, 7)],
        ],
        &[&[(0, 12), (0, 0), (8, 12), (8, 0)]],
        &[&[(0, 12), (0, 0), (5, 0), (8, 3), (8, 9), (5, 12), (0, 12)]],
        &[&[(8, 0), (0, 0), (0, 12), (8, 12)], &[(0, 6), (6, 6)]],
        &[
            &[(0, 12), (0, 0), (6, 0), (8, 2), (8, 5), (6, 7), (0, 7)],
            &[(4, 7), (8, 12)],
        ],
    ];
    let mut x = 81;
    for glyph in letters {
        if glyph.is_empty() {
            x += 9;
            continue;
        }
        for path in *glyph {
            for pair in path.windows(2) {
                let pos = |(xx, yy): Pt| (x + xx * 2 + (12 - yy) / 5, 39 + yy * 2);
                let a = pos(pair[0]);
                let b = pos(pair[1]);
                s.line((a.0 + 1, a.1), (b.0 + 1, b.1), GREEN);
                s.line((a.0, a.1 + 1), (b.0, b.1 + 1), MUTED);
                s.line(a, b, BRIGHT);
            }
        }
        x += 23;
    }

    if demo {
        s.rect((454, 21), 116, 37, PANEL);
        s.frame((454, 21), 116, 37, EDGE);
        s.rect((454, 21), 4, 37, GREEN);
        s.text((478, 29), "DEMO", 3, 3, LIME);
    }
    let num = course_id(game.course());
    let count = Course::ALL.len() as i32;
    s.text(
        (680, 20),
        &format!("COURSE   {num:02} / {count:02}"),
        1,
        2,
        MUTED,
    );
    s.text((680, 41), game.course().name(), 2, 3, BRIGHT);
    for i in 0..count {
        s.rect(
            (1000 - 20 * (count - i), 21),
            15,
            3,
            if i + 1 == num { GREEN } else { EDGE },
        );
    }
}

fn course_id(course: Course) -> i32 {
    match course {
        Course::TrainingFlats => 1,
        Course::CraterRim => 2,
        Course::NeedleValley => 3,
        Course::SwitchbackBasin => 4,
    }
}

fn flight_display(s: &mut Screen<'_>, view: &View<'_>) {
    let game = view.game;
    let ob = game.observe();
    s.rect(
        (FIELD_L, FIELD_T),
        FIELD_R - FIELD_L + 1,
        FIELD_B - FIELD_T + 1,
        GLASS,
    );
    for y in (FIELD_T + 4..FIELD_B).step_by(5) {
        s.line((FIELD_L + 1, y), (FIELD_R - 1, y), 0x040d09);
    }
    sky(s, game.course(), game.seed());
    ground(s, game);
    pad(s, ob.pad_left, ob.pad_right, ob.pad_y);
    let crash = matches!(ob.outcome, Outcome::Crashed(_));
    let foot = (wx(ob.x), wy(ob.y));
    s.clip = [FIELD_L + 1, FIELD_T + 1, FIELD_R, FIELD_B];
    if crash {
        wreck(s, foot);
    } else {
        let action = if ob.outcome == Outcome::Flying && !view.ready && !view.paused {
            view.action
        } else {
            Action::Coast
        };
        ship(s, foot, ob.angle, view.anim, action);
    }
    s.clip = FULL_CLIP;
    scope_frame(s);
    let fault_title = if view.mode == Mode::ForgeAvr {
        "AVR OFFLINE"
    } else {
        "FORGE HALTED"
    };
    let state = if view.policy_error.is_some() {
        fault_title
    } else if view.connecting {
        "CHECKING USB"
    } else if view.ready && view.mode == Mode::ForgeAvr {
        "AVR ONLINE"
    } else if view.ready {
        "STANDBY"
    } else if view.paused {
        "PAUSED"
    } else {
        match ob.outcome {
            Outcome::Flying => "IN FLIGHT",
            Outcome::Landed => "ON PAD",
            Outcome::Crashed(_) => "SIGNAL LOST",
        }
    };
    s.rect((42, 104), 5, 5, if crash { LIME } else { GREEN });
    s.text((54, 103), state, 1, 2, MUTED);
    s.text((173, 102), &format!("MASS {}", ob.mass), 1, 1, GREEN);
    let turn_accel = if ob.turn_fuel > 0 {
        crate::game::turn_authority(ob.mass)
    } else {
        0
    };
    s.text(
        (268, 102),
        &format!("TURN ACC {turn_accel}�/S�"),
        1,
        1,
        MUTED,
    );
    let alt = (ob.pad_y - ob.y).max(0);
    s.text((410, 102), &format!("PAD ALT {alt:03}"), 1, 1, MUTED);
    for (x, label, value, unit, limit_exceeded) in [
        (520, "TILT", ob.angle, "�", ob.angle.abs() > SAFE_ANGLE),
        (633, "SPIN", ob.spin, "�/S", ob.spin.abs() > SAFE_SPIN),
        (763, "H/S", ob.vx, "", ob.vx.abs() > SAFE_VX),
        (875, "V/S", ob.vy, "", ob.vy > SAFE_VY),
    ] {
        let (suffix, color) = if limit_exceeded {
            ("!", LIME)
        } else {
            ("", GREEN)
        };
        s.text(
            (x, 102),
            &format!("{label} {value:+04}{unit}{suffix}"),
            1,
            1,
            color,
        );
    }

    if game.course() == Course::SwitchbackBasin {
        s.text(
            (42, 122),
            &format!("GROUND CLR {:+04}", ob.ground_clearance),
            1,
            1,
            MUTED,
        );
        s.text(
            (207, 122),
            &format!("AHEAD CLR {:+04}", ob.ahead_clearance),
            1,
            1,
            if ob.ahead_clearance < 0 { LIME } else { MUTED },
        );
    }

    // Keep round messages on the opposite side of the glass from the lander.
    let x = if foot.0 > WIDTH as i32 / 2 {
        56
    } else {
        FIELD_R - 342
    };
    let at = (x, 194);
    if let Some(error) = view.policy_error {
        policy_fault(s, error, view.mode);
    } else if view.connecting {
        message(
            s,
            at,
            "CHECKING AVR",
            &[
                "LOOKING FOR THE CURIOSITY NANO",
                "ENTER TO FLY WHEN CONNECTED",
            ],
            Prompt::Key("F", "SWITCH TO FORGE (PC)"),
        );
    } else if view.ready {
        message(
            s,
            at,
            "READY TO DROP",
            &[
                if game.course() == Course::SwitchbackBasin {
                    "CLEAR BOTH RIDGES BEFORE DESCENT"
                } else {
                    "LAND SLOW AND LEVEL AT PAD CENTER"
                },
                "RELEASE AN ARROW AND SPIN CONTINUES",
                "TAP THE OTHER ARROW TO SLOW IT",
            ],
            Prompt::Key("ENTER", "LAUNCH"),
        );
    } else if view.paused && ob.outcome == Outcome::Flying {
        let title = if view.demo {
            "DEMO PAUSED"
        } else {
            "FLIGHT PAUSED"
        };
        message(
            s,
            at,
            title,
            &["DESCENT ON HOLD"],
            Prompt::Key("P", "RESUME"),
        );
    } else if let Some(landing) = game.landing_score() {
        landing_card(
            s,
            (x, 169),
            ob.score,
            landing,
            view.new_best,
            result_cue(view, "FLY AGAIN"),
        );
    } else if let Outcome::Crashed(reason) = ob.outcome {
        message(
            s,
            at,
            "LANDER LOST",
            &[reason.label()],
            result_cue(view, "RETRY"),
        );
    }
}

fn scope_frame(s: &mut Screen<'_>) {
    s.frame(
        (FIELD_L, FIELD_T),
        FIELD_R - FIELD_L + 1,
        FIELD_B - FIELD_T + 1,
        EDGE,
    );
    for (x, y, dx, dy) in [
        (FIELD_L, FIELD_T, 1, 1),
        (FIELD_R, FIELD_T, -1, 1),
        (FIELD_L, FIELD_B, 1, -1),
        (FIELD_R, FIELD_B, -1, -1),
    ] {
        s.line((x, y), (x + dx * 16, y), MUTED);
        s.line((x, y), (x, y + dy * 16), MUTED);
    }
    for n in 1..20 {
        let x = FIELD_L + n * (FIELD_R - FIELD_L) / 20;
        let l = if n % 5 == 0 { 6 } else { 3 };
        s.line((x, FIELD_B - 1), (x, FIELD_B - l), EDGE);
    }
    for n in 1..12 {
        let y = FIELD_T + n * (FIELD_B - FIELD_T) / 12;
        s.line((FIELD_L + 1, y), (FIELD_L + 5, y), EDGE);
        s.line((FIELD_R - 5, y), (FIELD_R - 1, y), EDGE);
    }
}

fn sky(s: &mut Screen<'_>, course: Course, seed: u64) {
    let mut state = 0xe4a93b61u32 ^ seed as u32 ^ (seed >> 32) as u32 ^ course_id(course) as u32;
    let mut next = || {
        state = state.wrapping_mul(1664525).wrapping_add(1013904223);
        state >> 8
    };
    for i in 0..102 {
        let x = FIELD_L + 13 + (next() % 946) as i32;
        let y = FIELD_T + 26 + (next() % 336) as i32;
        let c = match i % 9 {
            0 => MUTED,
            1..=3 => EDGE,
            _ => MESH,
        };
        s.dot((x, y), c);
        if i % 19 == 0 {
            s.line((x - 2, y), (x + 2, y), EDGE);
            s.line((x, y - 2), (x, y + 2), EDGE);
            s.dot((x, y), MUTED);
        }
    }
    // A distant crescent with broken latitude strokes.
    let (cx, cy) = match course {
        Course::TrainingFlats => (481, 170),
        Course::CraterRim => (851, 185),
        Course::NeedleValley => (345, 198),
        Course::SwitchbackBasin => (642, 157),
    };
    let rim = [
        (-19, -10),
        (-13, -19),
        (-3, -23),
        (7, -22),
        (16, -16),
        (22, -7),
        (23, 5),
        (18, 15),
        (8, 22),
        (0, 23),
    ];
    let night = [
        (-19, -10),
        (-9, -15),
        (0, -15),
        (8, -10),
        (12, -2),
        (12, 8),
        (8, 16),
        (0, 23),
    ];
    for contour in [&rim[..], &night[..]] {
        for ww in contour.windows(2) {
            s.line(
                (cx + ww[0].0, cy + ww[0].1),
                (cx + ww[1].0, cy + ww[1].1),
                EDGE,
            );
        }
    }
    s.path(
        &[(cx + 4, cy - 16), (cx + 12, cy - 14), (cx + 17, cy - 11)],
        MESH,
    );
    s.path(
        &[(cx + 14, cy + 7), (cx + 19, cy + 4), (cx + 21, cy + 1)],
        MESH,
    );

    // A low, unlit ridge gives the near terrain a separate silhouette.
    let mut last = (
        FIELD_L + 1,
        wy(if course == Course::SwitchbackBasin {
            356
        } else {
            492
        }),
    );
    for i in 1..=28 {
        let ridge = match course {
            Course::TrainingFlats => 394 + (next() % 55) as i32,
            Course::CraterRim => 343 + (next() % 112) as i32,
            Course::NeedleValley => 249 + (next() % 153) as i32,
            Course::SwitchbackBasin => {
                // A terraced mesa at each end and a long, recessed saddle.
                const MESA_RIM: [i32; 28] = [
                    356, 356, 312, 312, 309, 258, 258, 265, 322, 322, 388, 400, 400, 427, 427, 401,
                    401, 351, 350, 292, 292, 254, 254, 252, 325, 325, 351, 351,
                ];
                MESA_RIM[i as usize - 1]
            }
        };
        let p = (wx(i * 1000 / 28), wy(ridge));
        s.line(last, p, EDGE);
        if i % 3 == 0 {
            s.line(p, (p.0 + 13, p.1 + 14), MESH);
        }
        last = p;
    }
}

fn ground(s: &mut Screen<'_>, game: &Game) {
    let outline = game.terrain();
    for (idx, pts) in outline.windows(2).enumerate() {
        let a = (wx(pts[0].0), wy(pts[0].1));
        let b = (wx(pts[1].0), wy(pts[1].1));
        let span = (b.0 - a.0).max(1);
        for x in a.0..=b.0 {
            let y = a.1 + (x - a.0) * (b.1 - a.1) / span;
            for v in y.max(FIELD_T + 1)..FIELD_B {
                s.dot((x, v), if v % 5 == 0 { 0x0a1d13 } else { UNDER });
            }
        }
        // Adjacent shared vertices are joined by fractured strata down the face.
        let seam = |index: usize, (x, y): Pt, deep: bool| {
            let (off, drop) = if deep {
                (
                    ((index * 11) % 27) as i32 - 13,
                    42 + (index * 23 % 41) as i32,
                )
            } else {
                (((index * 7) % 17) as i32 - 8, 14 + (index * 13 % 18) as i32)
            };
            ((x + off).clamp(a.0, b.0), (y + drop).min(FIELD_B - 1))
        };
        let a1 = seam(idx, a, false);
        let b1 = seam(idx + 1, b, false);
        let a2 = seam(idx, a, true);
        let b2 = seam(idx + 1, b, true);
        s.line(a, a1, MESH);
        s.line(a1, b1, EDGE);
        s.line(a1, b2, MESH);
        s.line(b1, b2, MESH);
        s.line(a2, b2, MESH);
    }
    for pair in outline.windows(2) {
        s.lit(
            (wx(pair[0].0), wy(pair[0].1)),
            (wx(pair[1].0), wy(pair[1].1)),
            GREEN,
        );
    }
}

fn pad(s: &mut Screen<'_>, l: i32, r: i32, y: i32) {
    let (left, right, surface) = (wx(l), wx(r), wy(y));
    s.rect((left, surface), right - left + 1, 4, LIME);
    s.line((left, surface + 6), (right, surface + 6), EDGE);
    for x in (left + 4..right - 4).step_by(11) {
        s.line((x, surface + 6), (x + 3, surface + 3), MUTED);
    }
    for x in [left, right] {
        s.line((x, surface - 7), (x, surface), GREEN);
        s.rect((x - 1, surface - 8), 3, 2, BRIGHT);
    }
    // The split center stripe is the exact point used for the accuracy bonus.
    let cx = wx((l + r) / 2);
    for dy in [11, 19, 27] {
        s.line((cx, surface - dy), (cx, surface - dy + 3), EDGE);
    }
    s.path(
        &[
            (cx - 4, surface - 7),
            (cx, surface - 3),
            (cx + 4, surface - 7),
        ],
        BRIGHT,
    );
    s.rect((cx - 2, surface), 5, 4, BLACK);
    s.line((cx, surface - 1), (cx, surface + 6), BRIGHT);
    s.text(
        (cx - 12, (surface + 13).min(FIELD_B - 9)),
        "PAD",
        1,
        3,
        LIME,
    );
}

fn ship(s: &mut Screen<'_>, (x, y): Pt, angle: i32, anim: u32, fired: Action) {
    // Rotate in game space before projecting onto the rectangular glass.
    // The leg tips are at �LEG_HALF_WIDTH around the reported skid midpoint.
    let (sin, cos) = (angle as f32).to_radians().sin_cos();
    let x_scale = (FIELD_R - FIELD_L - 2) as f32 / 1000.0;
    let y_scale = (FIELD_B - FIELD_T - 4) as f32 / 600.0;
    let p = |xx: i32, yy: i32| {
        let hull_width = if yy <= -10 { 16.0 } else { 12.0 };
        let dx = xx as f32 * LEG_HALF_WIDTH as f32 * hull_width / 144.0;
        let dy = yy as f32 * LEG_HALF_WIDTH as f32 / 8.0;
        (
            x + ((dx * cos - dy * sin) * x_scale).round() as i32,
            y + ((dx * sin + dy * cos) * y_scale).round() as i32,
        )
    };
    let path = |s: &mut Screen<'_>, points: &[Pt], c: u32| {
        for pair in points.windows(2) {
            s.lit(p(pair[0].0, pair[0].1), p(pair[1].0, pair[1].1), c);
        }
    };
    if fired.thrusting() {
        let plume = 10 + ((anim / 2) % 8) as i32;
        path(s, &[(-4, -5), (-2, 0), (0, plume), (2, 2), (4, -5)], LIME);
        path(s, &[(-1, -5), (0, 3), (2, -5)], BRIGHT);
    }
    path(
        s,
        &[
            (-9, -15),
            (-7, -23),
            (-3, -26),
            (4, -26),
            (8, -22),
            (9, -15),
            (-9, -15),
        ],
        BRIGHT,
    );
    path(
        s,
        &[
            (-5, -22),
            (0, -24),
            (4, -22),
            (3, -18),
            (-4, -18),
            (-5, -22),
        ],
        GREEN,
    );
    path(
        s,
        &[(-9, -14), (9, -14), (7, -10), (-7, -10), (-9, -14)],
        GREEN,
    );
    path(s, &[(-2, -10), (-4, -6), (4, -6), (2, -10)], BRIGHT);
    for dir in [-1, 1] {
        path(s, &[(dir * 7, -12), (dir * 11, -8), (dir * 12, 0)], BRIGHT);
        path(s, &[(dir * 5, -10), (dir * 11, -4)], GREEN);
        path(s, &[(dir * 8, 0), (dir * 12, 0)], BRIGHT);
        for (level, mount) in [(-22, 7), (-12, 8)] {
            path(
                s,
                &[
                    (dir * mount, level - 1),
                    (dir * 11, level - 1),
                    (dir * 11, level + 1),
                    (dir * mount, level + 1),
                ],
                MUTED,
            );
        }
    }
    path(s, &[(4, -26), (7, -30), (10, -30)], MUTED);
    // A clockwise couple exhausts left at the cabin and right at the base.
    let turn = fired.rotation();
    if turn != 0 {
        let tip = 17 + (anim / 3 % 3) as i32;
        for (side, level) in [(-turn, -22), (turn, -12)] {
            path(
                s,
                &[
                    (side * 12, level - 2),
                    (side * tip, level),
                    (side * 12, level + 2),
                ],
                JET,
            );
            path(s, &[(side * 12, level), (side * 14, level)], BRIGHT);
        }
    }
}

fn wreck(s: &mut Screen<'_>, (cx, cy): Pt) {
    let x = cx.clamp(FIELD_L + 25, FIELD_R - 25);
    let y = cy.min(FIELD_B - 5);
    s.path(
        &[
            (x - 16, y - 1),
            (x - 11, y - 9),
            (x - 3, y - 4),
            (x - 7, y - 1),
        ],
        GREEN,
    );
    s.path(
        &[
            (x + 2, y - 1),
            (x + 3, y - 6),
            (x + 13, y - 9),
            (x + 9, y - 2),
        ],
        MUTED,
    );
    for (dx, dy) in [(-18, -10), (-12, -19), (-3, -22), (7, -17), (19, -13)] {
        s.lit((x + dx, y + dy), (x + dx * 5 / 4, y + dy * 5 / 4), LIME);
    }
}

fn card(s: &mut Screen<'_>, at: Pt, height: i32) {
    s.rect(at, 304, height, BLACK);
    s.frame(at, 304, height, EDGE);
    s.rect(at, 3, height, GREEN);
}

fn policy_fault(s: &mut Screen<'_>, error: &str, mode: Mode) {
    const COLUMNS: usize = 59;
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in error.split_whitespace() {
        if !line.is_empty() && line.chars().count() + 1 + word.chars().count() > COLUMNS {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        for c in word.chars() {
            if line.chars().count() == COLUMNS {
                lines.push(std::mem::take(&mut line));
            }
            line.push(c);
        }
        if lines.len() >= 6 {
            break;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    let avr = mode == Mode::ForgeAvr;
    let title = if avr {
        "FORGE (AVR) OFFLINE"
    } else {
        "FORGE (PC) OFFLINE"
    };
    let height = 98 + lines.len().min(6) as i32 * 17;
    let (x, y) = (259, 195);
    s.rect((x, y), 506, height, BLACK);
    s.frame((x, y), 506, height, EDGE);
    s.rect((x, y), 3, height, LIME);
    s.text((x + 17, y + 15), title, 3, 2, BRIGHT);
    for (i, text) in lines.iter().take(6).enumerate() {
        s.text((x + 17, y + 51 + 17 * i as i32), text, 1, 1, GREEN);
    }
    let row = y + height - 35;
    prompt(
        s,
        (x + 17, row),
        Prompt::Key("R/ENTER", if avr { "RECONNECT" } else { "RETRY MODEL" }),
    );
    if avr {
        prompt(s, (x + 198, row), Prompt::Key("F", "FORGE (PC)"));
    }
    prompt(s, (x + 354, row), Prompt::Key("TAB", "CHANGE MODE"));
}

enum Prompt<'a> {
    Key(&'a str, &'a str),
    NextLayout,
}

fn result_cue(view: &View<'_>, manual: &'static str) -> Prompt<'static> {
    if view.demo && view.paused {
        Prompt::Key("P", "RESUME DEMO")
    } else if view.demo {
        Prompt::NextLayout
    } else {
        Prompt::Key("R", manual)
    }
}

fn prompt(s: &mut Screen<'_>, (x, y): Pt, cue: Prompt<'_>) {
    match cue {
        Prompt::NextLayout => s.text((x, y + 7), "NEXT LAYOUT STARTS AUTOMATICALLY", 1, 1, GREEN),
        Prompt::Key(key, command) => {
            let w = keycap(s, (x, y), key);
            s.text((x + w + 9, y + 7), command, 1, 2, GREEN);
        }
    }
}

fn message(s: &mut Screen<'_>, (x, y): Pt, title: &str, lines: &[&str], cue: Prompt<'_>) {
    let offset = (lines.len() as i32 - 1) * 17;
    card(s, (x, y), 103 + offset);
    s.text((x + 17, y + 13), title, 3, 2, BRIGHT);
    for (i, line) in lines.iter().enumerate() {
        s.text((x + 17, y + 43 + i as i32 * 17), line, 1, 1, MUTED);
    }
    prompt(s, (x + 17, y + 68 + offset), cue);
}

fn landing_card(
    s: &mut Screen<'_>,
    (x, y): Pt,
    score: i32,
    parts: LandingScore,
    new_best: bool,
    cue: Prompt<'_>,
) {
    card(s, (x, y), 226);
    s.text((x + 17, y + 15), "SOFT LANDING", 2, 2, BRIGHT);
    if new_best {
        s.rect((x + 209, y + 12), 80, 20, LIME);
        s.text((x + 215, y + 18), "NEW BEST", 1, 2, BLACK);
    }
    s.text((x + 17, y + 44), &format!("{score:06} PTS"), 3, 2, LIME);
    s.line((x + 17, y + 76), (x + 286, y + 76), EDGE);
    for (i, (label, points)) in [
        ("COURSE", parts.base),
        ("MAIN + TURN FUEL", parts.fuel),
        ("PAD CENTER", parts.center),
        ("SOFT TOUCHDOWN", parts.softness),
    ]
    .into_iter()
    .enumerate()
    {
        let row = y + 88 + i as i32 * 22;
        s.text((x + 17, row), label, 1, 2, MUTED);
        let amount = format!("+{points}");
        s.text(
            (x + 287 - amount.len() as i32 * 9, row),
            &amount,
            1,
            2,
            BRIGHT,
        );
    }
    s.line((x + 17, y + 177), (x + 286, y + 177), EDGE);
    prompt(s, (x + 17, y + 190), cue);
}

fn instruments(s: &mut Screen<'_>, view: &View<'_>) {
    let ob = view.game.observe();
    let y = 572;
    s.rect((FIELD_L, y), 974, 78, PANEL);
    s.line((FIELD_L, y), (FIELD_R, y), EDGE);
    s.line((FIELD_L, y + 77), (FIELD_R, y + 77), EDGE);
    for x in [263, 475, 721] {
        s.line((x, y + 12), (x, y + 65), EDGE);
    }
    s.text((42, y + 10), "FUEL", 1, 3, MUTED);
    for (row, label, percent) in [(y + 29, "MAIN", ob.fuel), (y + 52, "TURN", ob.turn_fuel)] {
        s.text((42, row + 3), label, 1, 2, MUTED);
        let (reading, ink) = match percent {
            0 => ("EMPTY".into(), LIME),
            1..20 => (format!("{percent}%!"), LIME),
            _ => (format!("{percent}%"), BRIGHT),
        };
        s.text((87, row), &reading, 2, 2, ink);
        let lit = if percent < 20 { LIME } else { GREEN };
        for i in 0..12 {
            s.rect(
                (158 + i * 7, row + 2),
                5,
                10,
                if i * 100 < percent * 12 { lit } else { EDGE },
            );
        }
    }
    s.text((280, y + 10), "GRAVITY", 1, 3, MUTED);
    s.text((389, y + 10), &format!("{} U/S�", ob.gravity), 1, 1, MUTED);
    let gravity_name = match view.game.course() {
        Course::TrainingFlats => "LOW",
        Course::CraterRim => "NORMAL",
        Course::NeedleValley => "HIGH",
        Course::SwitchbackBasin => "ELEVATED",
    };
    s.text((280, y + 29), gravity_name, 3, 3, BRIGHT);
    let main_accel = if ob.fuel > 0 {
        crate::game::main_authority(ob.mass)
    } else {
        0
    };
    s.text(
        (280, y + 58),
        &format!("MAIN ACCEL  {main_accel} U/S�"),
        1,
        1,
        GREEN,
    );
    s.text((493, y + 14), "SCORE", 1, 3, MUTED);
    s.text((493, y + 34), &format!("{:06}", ob.score), 3, 3, BRIGHT);
    let best = if view.best > 0 {
        format!("{:06}", view.best)
    } else {
        "--".into()
    };
    s.text((618, y + 14), "MODE BEST", 1, 2, MUTED);
    s.text((618, y + 40), &best, 2, 2, GREEN);
    s.text((739, y + 14), "MODE", 1, 3, MUTED);
    s.text(
        (739, y + 34),
        crate::desktop::mode_name(view.mode),
        3,
        3,
        BRIGHT,
    );
}

fn keycap(s: &mut Screen<'_>, (x, y): Pt, key: &str) -> i32 {
    let text_width = key.len() as i32 * 9 - 2;
    let width = (text_width + 10).max(22);
    s.rect((x, y), width, 21, PANEL);
    s.frame((x, y), width, 21, EDGE);
    match key {
        "<" | ">" | "^" => {
            let (cx, cy) = (x + width / 2, y + 10);
            match key {
                "<" => {
                    s.line((cx - 4, cy), (cx + 4, cy), BRIGHT);
                    s.path(&[(cx - 1, cy - 3), (cx - 4, cy), (cx - 1, cy + 3)], BRIGHT);
                }
                ">" => {
                    s.line((cx - 4, cy), (cx + 4, cy), BRIGHT);
                    s.path(&[(cx + 1, cy - 3), (cx + 4, cy), (cx + 1, cy + 3)], BRIGHT);
                }
                _ => {
                    s.line((cx, cy - 4), (cx, cy + 4), BRIGHT);
                    s.path(&[(cx - 3, cy - 1), (cx, cy - 4), (cx + 3, cy - 1)], BRIGHT);
                }
            }
        }
        _ => s.text((x + (width - text_width) / 2, y + 6), key, 1, 2, BRIGHT),
    }
    width
}

fn controls(s: &mut Screen<'_>, demo: bool) {
    let y = 671;
    keycap(s, (25, y), "<");
    keycap(s, (51, y), ">");
    s.text((81, y + 7), "ROTATE", 1, 2, MUTED);
    keycap(s, (151, y), "^");
    keycap(s, (177, y), "SPACE");
    s.text((238, y + 7), "THRUST", 1, 2, MUTED);
    for (x, key, label) in [
        (300, "R", "RETRY"),
        (385, "TAB", "MODE"),
        (472, "1-4", "COURSE"),
        (577, "N", "NEW LAYOUT"),
        (710, "P", "PAUSE"),
        (795, "D", if demo { "STOP DEMO" } else { "DEMO" }),
        (918, "ESC", "EXIT"),
    ] {
        let w = keycap(s, (x, y), key);
        s.text((x + w + 8, y + 7), label, 1, 2, MUTED);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_indicator_preserves_pilot_and_footer_gaps() {
        let game = Game::new(Course::SwitchbackBasin, 12);
        let frame = |demo| {
            let mut pixels = vec![0; WIDTH * HEIGHT];
            render(
                &mut pixels,
                &View {
                    game: &game,
                    mode: Mode::ForgeAvr,
                    demo,
                    ready: false,
                    paused: false,
                    action: Action::Coast,
                    anim: 0,
                    best: 0,
                    new_best: false,
                    policy_error: None,
                    connecting: false,
                },
            );
            pixels
        };
        let normal = frame(false);
        let looping = frame(true);
        let region = |frame: &[u32], x: usize, y: usize, w: usize, h: usize| -> Vec<u32> {
            (y..y + h)
                .flat_map(|row| frame[row * WIDTH + x..row * WIDTH + x + w].iter().copied())
                .collect()
        };
        assert!(!region(&normal, 454, 21, 116, 37).contains(&LIME));
        assert!(region(&looping, 454, 21, 116, 37).contains(&LIME));
        let pilot = region(&normal, 739, 606, 255, 22);
        assert!(pilot.contains(&BRIGHT));
        assert_eq!(pilot, region(&looping, 739, 606, 255, 22));
        for image in [&normal, &looping] {
            assert!(region(image, 795, 671, 22, 21).contains(&BRIGHT));
            for x in [295, 378, 466, 569, 701, 790, 912, 1000] {
                assert!(region(image, x, 671, 1, 21).iter().all(|&p| p == BLACK));
            }
        }
    }

    #[test]
    fn opposite_mounts_fire_together_and_main_burn_is_independent() {
        // Sample beyond the nozzle blocks in cabin-left/right, base-left/right
        // order, then look below the skids for the main plume.
        let plumes = |fired| {
            let mut pixels = vec![BLACK; WIDTH * HEIGHT];
            ship(
                &mut Screen {
                    pixels: &mut pixels,
                    clip: FULL_CLIP,
                },
                (100, 100),
                0,
                0,
                fired,
            );
            let contains = |x: i32, y: i32, color| {
                (y - 2..=y + 2).any(|row| {
                    (x - 2..=x + 2).any(|col| pixels[row as usize * WIDTH + col as usize] == color)
                })
            };
            [
                contains(82, 79, JET),
                contains(118, 79, JET),
                contains(82, 88, JET),
                contains(118, 88, JET),
                contains(100, 109, LIME),
            ]
        };
        assert_eq!(
            plumes(Action::RotateRight),
            [true, false, false, true, false]
        );
        assert_eq!(
            plumes(Action::RotateLeft),
            [false, true, true, false, false]
        );
        assert_eq!(
            plumes(Action::ThrustRight),
            [true, false, false, true, true]
        );
        assert_eq!(plumes(Action::ThrustLeft), [false, true, true, false, true]);
        assert_eq!(plumes(Action::Thrust), [false, false, false, false, true]);
        assert_eq!(plumes(Action::Coast), [false; 5]);
    }

    #[test]
    fn players_show_no_rotation_exhaust_from_spin_or_an_inactive_round() {
        let mut game = Game::new(Course::TrainingFlats, 0);
        game.step(Action::RotateRight);
        assert!(game.observe().spin > 0);
        let frame = |game: &Game, mode, action, ready, paused| {
            let mut pixels = vec![0; WIDTH * HEIGHT];
            render(
                &mut pixels,
                &View {
                    game,
                    mode,
                    action,
                    ready,
                    paused,
                    anim: 0,
                    best: 0,
                    new_best: false,
                    policy_error: None,
                    connecting: false,
                    demo: false,
                },
            );
            pixels
        };
        for mode in [Mode::Human, Mode::Rule, Mode::Forge, Mode::ForgeAvr] {
            assert!(frame(&game, mode, Action::RotateRight, false, false).contains(&JET));
            assert!(!frame(&game, mode, Action::Coast, false, false).contains(&JET));
            for (ready, paused) in [(true, false), (false, true)] {
                assert!(
                    frame(&game, mode, Action::ThrustRight, ready, paused)
                        == frame(&game, mode, Action::Coast, ready, paused)
                );
            }
        }
        while game.observe().outcome == Outcome::Flying {
            game.step(Action::Coast);
        }
        assert!(
            frame(&game, Mode::Human, Action::ThrustRight, false, false)
                == frame(&game, Mode::Human, Action::Coast, false, false)
        );
    }
}
