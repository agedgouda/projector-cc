//! golf-core: hole geometry and deterministic top-down ball physics.
//!
//! Determinism rules (browser WASM and native server must agree bit-for-bit):
//! - f64 with only `+ - * /` and `sqrt` (IEEE-754 correctly rounded on every target)
//! - trig only through `libm`, never std
//! - no `mul_add`, `powf` or other platform-dependent math
//! - never produce NaN (WASM NaN bit patterns are not deterministic)
//! - fixed timestep, integer shot inputs
//!
//! The physics constants below are part of every hole version: changing any of
//! them changes the result of old links. The golden tests guard against that.
//!
//! A course is a list of holes played in order; challenge links name a course
//! version, and old courses and holes are never changed or removed.

use core::f64::consts::TAU;
use core::fmt;
use core::ops::{Add, Mul, Sub};

// ---------------------------------------------------------------------------
// Physics constants (world units; y grows downward like the screen)

/// Fixed simulation timestep in seconds.
pub const DT: f64 = 1.0 / 240.0;
pub const BALL_RADIUS: f64 = 6.0;
/// Launch speed at full power, units per second.
pub const MAX_SPEED: f64 = 1200.0;
/// Rolling friction as a constant deceleration, units per second squared.
pub const FRICTION: f64 = 500.0;
/// Fraction of normal velocity kept after hitting a wall.
pub const RESTITUTION: f64 = 0.75;
/// Below this speed the ball is considered at rest.
pub const STOP_SPEED: f64 = 2.0;
/// Over the cup, the ball drops if slower than a limit that runs from this at
/// dead center down to `CAPTURE_SPEED_EDGE` at the rim; faster and it lips out.
/// These are the limits of holes v1 and v2; later holes drop faster balls
/// (see `Capture`).
pub const CAPTURE_SPEED_CENTER: f64 = 500.0;
pub const CAPTURE_SPEED_EDGE: f64 = 250.0;
/// The cup on holes v1 and v2.
const CAPTURE_V1: Capture = Capture {
    center: CAPTURE_SPEED_CENTER,
    edge: CAPTURE_SPEED_EDGE,
};
/// A more forgiving cup, for v3 to v5: balls this much faster still drop.
const CAPTURE_EASY: Capture = Capture {
    center: 800.0,
    edge: 450.0,
};
/// From v6 on: about halfway back from the easy cup to the first one, so a
/// ball has to be slowing down to drop.
const CAPTURE_FIRM: Capture = Capture {
    center: 600.0,
    edge: 320.0,
};

/// The windmill photo's sails: a cross of four, each sail to one side of its
/// stock. Blade 0 points straight down at tick 0. The sails drawn reach 149
/// from the hub; the blade touches the ground only within 112, while it is
/// near the tunnel, so its contact never moves too fast for
/// `blades_cannot_make_the_ball_tunnel`. A turn takes 6 s.
const PHOTO_WINDMILL: Windmill = Windmill {
    hub_x: 486.0,
    ground_y: 606.5,
    hub_height: 104.0,
    blade_length: 112.0,
    blade_half_width: 14.5,
    blade_offset: -2.5,
    blades: 4,
    period: 1440,
};
/// Downhill through the windmill photo's tunnel and on out from under the
/// roof, so the ball never stops out of sight.
const PHOTO_MILL_SLOPES: &[Slope] = &[Slope {
    min: Vec2::new(470.0, 400.0),
    max: Vec2::new(500.0, 606.5),
    accel: Vec2::new(0.0, -900.0),
}];
/// Safety cap so a single shot always ends.
pub const MAX_STEPS_PER_SHOT: u32 = 240 * 10;
/// Shot angles are in units of a full turn divided by this.
pub const ANGLE_STEPS: u16 = 4096;

// A ball can never move more than its radius in one step, so it cannot tunnel
// through a wall and we need no swept collision.
const _: () = assert!(MAX_SPEED * DT < BALL_RADIUS);

// ---------------------------------------------------------------------------
// Math

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Vec2 {
    pub x: f64,
    pub y: f64,
}

impl Vec2 {
    pub const ZERO: Vec2 = Vec2::new(0.0, 0.0);

    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    pub fn dot(self, o: Vec2) -> f64 {
        self.x * o.x + self.y * o.y
    }

    pub fn len_sq(self) -> f64 {
        self.dot(self)
    }

    /// `f64::sqrt` is IEEE correctly rounded on every target, so it is safe.
    pub fn len(self) -> f64 {
        self.len_sq().sqrt()
    }
}

impl Add for Vec2 {
    type Output = Vec2;
    fn add(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x + o.x, self.y + o.y)
    }
}

impl Sub for Vec2 {
    type Output = Vec2;
    fn sub(self, o: Vec2) -> Vec2 {
        Vec2::new(self.x - o.x, self.y - o.y)
    }
}

impl Mul<f64> for Vec2 {
    type Output = Vec2;
    fn mul(self, s: f64) -> Vec2 {
        Vec2::new(self.x * s, self.y * s)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Segment {
    pub a: Vec2,
    pub b: Vec2,
}

impl Segment {
    pub const fn new(ax: f64, ay: f64, bx: f64, by: f64) -> Self {
        Self {
            a: Vec2::new(ax, ay),
            b: Vec2::new(bx, by),
        }
    }

    /// Closest point on the segment to `p`. Segments must have non-zero length.
    pub fn closest_point(&self, p: Vec2) -> Vec2 {
        let ab = self.b - self.a;
        let t = ((p - self.a).dot(ab) / ab.len_sq()).clamp(0.0, 1.0);
        self.a + ab * t
    }
}

// ---------------------------------------------------------------------------
// Holes

#[derive(Debug)]
pub struct Hole {
    /// Stored in challenge tokens. Old versions are never removed or changed.
    pub version: u8,
    pub par: u8,
    pub tee: Vec2,
    pub cup: Vec2,
    pub cup_radius: f64,
    /// How fast a ball over the cup can be moving and still drop.
    pub capture: Capture,
    /// Closed course boundary, for drawing the floor. Its edges are walls.
    pub outline: &'static [Vec2],
    pub walls: &'static [Segment],
    /// Not holed after this many shots: score is `max_strokes + 1`.
    pub max_strokes: u8,
    pub windmill: Option<Windmill>,
    /// Ground that slopes: inside each, the ball is pushed downhill.
    pub slopes: &'static [Slope],
    /// The top of a ramp the ball can't come back down, if the hole has one.
    pub gate: Option<Gate>,
    /// Places to finish for a set score, instead of a cup.
    pub targets: &'static [Target],
}

/// A one-way line across the top of a ramp, at `y` from `x0` to `x1`. Once
/// the ball's centre is above it (smaller y) it is a wall, so the ball can't
/// come back. A ball that comes to rest above it has finished the hole: if it
/// found no target, the hole scores `miss`.
#[derive(Debug)]
pub struct Gate {
    pub y: f64,
    pub x0: f64,
    pub x1: f64,
    pub miss: u8,
}

/// Somewhere the ball can finish for a set score. A hole finished here
/// scores the shots taken before the last one, plus `score`.
#[derive(Debug)]
pub struct Target {
    pub shape: TargetShape,
    pub score: u8,
    /// Where the client shows the score.
    pub label: Vec2,
}

#[derive(Debug)]
pub enum TargetShape {
    /// A cup: the ball drops by the hole's `capture` limits, as into the
    /// hole's own cup.
    Cup { center: Vec2, radius: f64 },
    /// A trough along `path`: the ball drops in if its centre comes within
    /// `half_width` of the path while slower than `max_speed`.
    Channel {
        path: &'static [Vec2],
        half_width: f64,
        max_speed: f64,
    },
}

impl Target {
    /// Whether a ball here at this speed drops in.
    fn catches(&self, p: Vec2, speed: f64, capture: &Capture) -> bool {
        match self.shape {
            TargetShape::Cup { center, radius } => {
                let dist_sq = (p - center).len_sq();
                if dist_sq >= radius * radius {
                    return false;
                }
                let off_center = dist_sq.sqrt() / radius;
                speed < capture.center + (capture.edge - capture.center) * off_center
            }
            TargetShape::Channel {
                path,
                half_width,
                max_speed,
            } => {
                speed < max_speed
                    && path.windows(2).any(|w| {
                        let seg = Segment::new(w[0].x, w[0].y, w[1].x, w[1].y);
                        (p - seg.closest_point(p)).len_sq() < half_width * half_width
                    })
            }
        }
    }
}

/// Speed limits for dropping into the cup: `center` for a ball over the
/// cup's center, falling evenly to `edge` at the rim.
#[derive(Debug)]
pub struct Capture {
    pub center: f64,
    pub edge: f64,
}

/// A sloping patch of ground: a ball whose centre is inside the rectangle is
/// pushed by `accel` (units per second squared) and never comes to rest
/// there. Steeper than friction, it always rolls out downhill.
#[derive(Debug)]
pub struct Slope {
    pub min: Vec2,
    pub max: Vec2,
    pub accel: Vec2,
}

impl Slope {
    fn contains(&self, p: Vec2) -> bool {
        p.x > self.min.x && p.x < self.max.x && p.y > self.min.y && p.y < self.max.y
    }
}

/// A windmill across the lane, its turning blades in front of a tunnel
/// through the house. Seen from the front, a blade that points far enough
/// down reaches the ground; where it does, it is a short wall along the
/// house front that moves across the tunnel mouth as the sails turn.
///
/// Its clock is a tick count that goes up one per physics step and wraps at
/// `period`. Every shot records the tick it was taken on (`Shot::tick`), so a
/// replay sees the blades exactly where the player did.
#[derive(Debug)]
pub struct Windmill {
    /// The hub's x; the blades turn about it.
    pub hub_x: f64,
    /// The line along the house front where blades touch the ground.
    pub ground_y: f64,
    /// Height of the hub above the ground, and blade length, in world units.
    pub hub_height: f64,
    pub blade_length: f64,
    /// Half the width of a blade.
    pub blade_half_width: f64,
    /// How far the blade's middle sits to one side of the line from the hub,
    /// along `(cos a, -sin a)` for a blade at angle `a`: a sail mounted on
    /// one side of its stock. Zero on v2, whose results must not change.
    pub blade_offset: f64,
    pub blades: u32,
    /// Steps for one full turn of the sails.
    pub period: u32,
}

impl Windmill {
    /// Angle of blade `k` from straight down, in radians, at `tick`. A blade
    /// at angle `a` points along `(sin a, cos a)` from the hub: it swings from
    /// down toward +x, anticlockwise on screen.
    pub fn blade_angle(&self, tick: u32, k: u32) -> f64 {
        let t = (tick % self.period + k * (self.period / self.blades)) % self.period;
        t as f64 * (TAU / self.period as f64)
    }

    /// Where blade `k` meets the ground at `tick`, if it reaches it.
    pub fn blade_on_ground(&self, tick: u32, k: u32) -> Option<Segment> {
        let a = self.blade_angle(tick, k);
        let (sin, cos) = (libm::sin(a), libm::cos(a));
        // The blade's centre line reaches the ground at
        // (hub_height + offset * sin) / cos along it; it must be at least
        // that long. With no offset this is exactly the plain calculation.
        let o = self.blade_offset;
        if cos * self.blade_length <= self.hub_height + o * sin {
            return None;
        }
        let x = self.hub_x + self.hub_height * sin / cos + o / cos;
        let half = self.blade_half_width / cos;
        Some(Segment::new(
            x - half,
            self.ground_y,
            x + half,
            self.ground_y,
        ))
    }

    /// How fast blade `k`'s ground contact slides along x at `tick`, units
    /// per second. Only meaningful while it touches the ground.
    pub fn blade_speed(&self, tick: u32, k: u32) -> f64 {
        let a = self.blade_angle(tick, k);
        let (sin, cos) = (libm::sin(a), libm::cos(a));
        let turn_rate = TAU / (self.period as f64 * DT);
        (self.hub_height + self.blade_offset * sin) / (cos * cos) * turn_rate
    }

    /// The most a blade's ground contact can ever move, units per second.
    pub fn max_blade_speed(&self) -> f64 {
        let o = self.blade_offset.abs();
        let min_cos = (self.hub_height - o) / self.blade_length;
        (self.hub_height + o) / (min_cos * min_cos) * (TAU / (self.period as f64 * DT))
    }
}

/// Version 1: a dogleg, measured from the course photo the client draws
/// (scripts/make-photo.py): 1 world unit is 2 photo pixels, from the photo's
/// top-left corner. Edges are the inner faces of the walls in the photo, so
/// they lean slightly, as the photo does. The tee is at the bottom of the
/// left-hand lane and the cup is around the corner in the top right.
static HOLE_V1_OUTLINE: [Vec2; 8] = [
    Vec2::new(425.0, 95.0),
    Vec2::new(739.0, 92.5),
    Vec2::new(777.5, 134.0),
    Vec2::new(783.5, 428.0),
    Vec2::new(576.5, 428.0),
    Vec2::new(578.0, 898.5),
    Vec2::new(372.5, 898.5),
    Vec2::new(382.5, 137.5),
];

static HOLE_V1_WALLS: [Segment; 8] = [
    Segment::new(425.0, 95.0, 739.0, 92.5),
    Segment::new(739.0, 92.5, 777.5, 134.0),
    Segment::new(777.5, 134.0, 783.5, 428.0),
    Segment::new(783.5, 428.0, 576.5, 428.0),
    Segment::new(576.5, 428.0, 578.0, 898.5),
    Segment::new(578.0, 898.5, 372.5, 898.5),
    Segment::new(372.5, 898.5, 382.5, 137.5),
    Segment::new(382.5, 137.5, 425.0, 95.0),
];

static HOLES: [Hole; 9] = [
    Hole {
        version: 1,
        par: 2,
        tee: Vec2::new(473.5, 821.5),
        cup: Vec2::new(688.0, 245.0),
        cup_radius: 10.0,
        capture: CAPTURE_V1,
        outline: &HOLE_V1_OUTLINE,
        walls: &HOLE_V1_WALLS,
        max_strokes: 10,
        gate: None,
        targets: &[],
        windmill: None,
        slopes: &[],
    },
    Hole {
        version: 2,
        par: 2,
        tee: Vec2::new(470.0, 840.0),
        cup: Vec2::new(530.0, 210.0),
        cup_radius: 10.0,
        capture: CAPTURE_V1,
        outline: &HOLE_V2_OUTLINE,
        walls: &HOLE_V2_WALLS,
        max_strokes: 10,
        gate: None,
        targets: &[],
        windmill: Some(Windmill {
            hub_x: 500.0,
            ground_y: 486.0,
            hub_height: 30.0,
            blade_length: 42.0,
            blade_half_width: 5.0,
            blade_offset: 0.0,
            blades: 4,
            period: 960,
        }),
        // The tunnel runs downhill toward the cup and on out past the roof,
        // so the ball never stops out of sight under the house.
        slopes: &[Slope {
            min: Vec2::new(482.0, 360.0),
            max: Vec2::new(518.0, 480.0),
            accel: Vec2::new(0.0, -900.0),
        }],
    },
    Hole {
        version: 3,
        par: 2,
        tee: Vec2::new(451.0, 935.0),
        cup: Vec2::new(521.5, 220.5),
        cup_radius: 14.0,
        capture: CAPTURE_EASY,
        outline: &HOLE_V3_OUTLINE,
        walls: &HOLE_V3_WALLS,
        max_strokes: 10,
        gate: None,
        targets: &[],
        windmill: Some(PHOTO_WINDMILL),
        slopes: PHOTO_MILL_SLOPES,
    },
    // The dogleg again, with the more forgiving cup.
    Hole {
        version: 4,
        par: 2,
        tee: Vec2::new(473.5, 821.5),
        cup: Vec2::new(688.0, 245.0),
        cup_radius: 10.0,
        capture: CAPTURE_EASY,
        outline: &HOLE_V1_OUTLINE,
        walls: &HOLE_V1_WALLS,
        max_strokes: 10,
        gate: None,
        targets: &[],
        windmill: None,
        slopes: &[],
    },
    Hole {
        version: 5,
        par: 3,
        tee: Vec2::new(512.0, 930.0),
        // No cup: the targets take its place.
        cup: Vec2::new(0.0, 0.0),
        cup_radius: 0.0,
        capture: CAPTURE_EASY,
        outline: &HOLE_V5_OUTLINE,
        walls: &HOLE_V5_WALLS,
        max_strokes: 10,
        windmill: None,
        slopes: HOLE_V5_RAMP,
        gate: Some(Gate {
            y: 424.0,
            x0: 471.5,
            x1: 553.0,
            miss: 5,
        }),
        targets: &HOLE_V5_TARGETS,
    },
    // The dogleg and the windmill photo again, with the firmer cup.
    Hole {
        version: 6,
        par: 2,
        tee: Vec2::new(473.5, 821.5),
        cup: Vec2::new(688.0, 245.0),
        cup_radius: 10.0,
        capture: CAPTURE_FIRM,
        outline: &HOLE_V1_OUTLINE,
        walls: &HOLE_V1_WALLS,
        max_strokes: 10,
        gate: None,
        targets: &[],
        windmill: None,
        slopes: &[],
    },
    Hole {
        version: 7,
        par: 2,
        tee: Vec2::new(451.0, 935.0),
        cup: Vec2::new(521.5, 220.5),
        cup_radius: 14.0,
        capture: CAPTURE_FIRM,
        outline: &HOLE_V3_OUTLINE,
        walls: &HOLE_V3_WALLS,
        max_strokes: 10,
        gate: None,
        targets: &[],
        windmill: Some(PHOTO_WINDMILL),
        slopes: PHOTO_MILL_SLOPES,
    },
    // The final hole again, its logo shrunk (final2.webp), so finishing
    // nowhere is likelier than the red trough, and the troughs catch only
    // slower balls, so a firmer putt rolls over the red into the arrow.
    Hole {
        version: 8,
        par: 3,
        tee: Vec2::new(512.0, 930.0),
        cup: Vec2::new(0.0, 0.0),
        cup_radius: 0.0,
        capture: CAPTURE_FIRM,
        outline: &HOLE_V5_OUTLINE,
        walls: &HOLE_V5_WALLS,
        max_strokes: 10,
        windmill: None,
        slopes: HOLE_V5_RAMP,
        gate: Some(Gate {
            y: 424.0,
            x0: 471.5,
            x1: 553.0,
            miss: 5,
        }),
        targets: &HOLE_V8_TARGETS,
    },
    // Version 8 with a harder white arrow: narrower, and it catches only
    // slower balls.
    Hole {
        version: 9,
        par: 3,
        tee: Vec2::new(512.0, 930.0),
        cup: Vec2::new(0.0, 0.0),
        cup_radius: 0.0,
        capture: CAPTURE_FIRM,
        outline: &HOLE_V5_OUTLINE,
        walls: &HOLE_V5_WALLS,
        max_strokes: 10,
        windmill: None,
        slopes: HOLE_V5_RAMP,
        gate: Some(Gate {
            y: 424.0,
            x0: 471.5,
            x1: 553.0,
            miss: 5,
        }),
        targets: &HOLE_V9_TARGETS,
    },
];

/// Version 2: the windmill. A straight lane with the windmill house across
/// it; the only way through is the tunnel in the middle (x 482 to 518), and
/// the sails sweep across its mouth. Drawn by the client, not a photo.
static HOLE_V2_OUTLINE: [Vec2; 4] = [
    Vec2::new(380.0, 100.0),
    Vec2::new(620.0, 100.0),
    Vec2::new(620.0, 900.0),
    Vec2::new(380.0, 900.0),
];

static HOLE_V2_WALLS: [Segment; 10] = [
    Segment::new(380.0, 100.0, 620.0, 100.0),
    Segment::new(620.0, 100.0, 620.0, 900.0),
    Segment::new(620.0, 900.0, 380.0, 900.0),
    Segment::new(380.0, 900.0, 380.0, 100.0),
    // House, left of the tunnel: back, tunnel side, front.
    Segment::new(380.0, 400.0, 482.0, 400.0),
    Segment::new(482.0, 400.0, 482.0, 480.0),
    Segment::new(482.0, 480.0, 380.0, 480.0),
    // House, right of the tunnel.
    Segment::new(518.0, 400.0, 620.0, 400.0),
    Segment::new(518.0, 400.0, 518.0, 480.0),
    Segment::new(518.0, 480.0, 620.0, 480.0),
];

/// Version 3: the windmill photo (golf-client/assets/hole2.webp, made by
/// scripts/make-hole2.py), measured like v1: 1 world unit is 2 photo pixels,
/// from the photo's top-left corner. A straight lane with the windmill house
/// across it: a wooden beam from wall to wall and the mill in the middle.
/// The only way through is the tunnel under the mill (x 470 to 500), from
/// the arch at its front to the back edge of the roof.
static HOLE_V3_OUTLINE: [Vec2; 4] = [
    Vec2::new(349.0, 98.5),
    Vec2::new(621.0, 98.5),
    Vec2::new(621.0, 1003.0),
    Vec2::new(349.0, 1003.0),
];

static HOLE_V3_WALLS: [Segment; 28] = [
    Segment::new(349.0, 98.5, 621.0, 98.5),
    Segment::new(621.0, 98.5, 621.0, 1003.0),
    Segment::new(621.0, 1003.0, 349.0, 1003.0),
    Segment::new(349.0, 1003.0, 349.0, 98.5),
    // Left of the tunnel: beam back, mill gallery and roof, tunnel side,
    // the brick base's front, beam front.
    Segment::new(349.0, 494.0, 409.5, 494.0),
    Segment::new(409.5, 494.0, 409.5, 478.5),
    Segment::new(409.5, 478.5, 423.0, 478.5),
    Segment::new(423.0, 478.5, 424.0, 439.0),
    Segment::new(424.0, 439.0, 459.0, 414.0),
    Segment::new(459.0, 414.0, 470.0, 414.0),
    Segment::new(470.0, 414.0, 470.0, 606.5),
    Segment::new(470.0, 606.5, 452.5, 605.0),
    Segment::new(452.5, 605.0, 440.0, 596.5),
    Segment::new(440.0, 596.5, 411.0, 572.5),
    Segment::new(411.0, 572.5, 409.0, 554.0),
    Segment::new(409.0, 554.0, 349.0, 554.0),
    // Right of the tunnel, the same way round.
    Segment::new(621.0, 494.0, 560.0, 494.0),
    Segment::new(560.0, 494.0, 560.0, 478.5),
    Segment::new(560.0, 478.5, 546.5, 478.5),
    Segment::new(546.5, 478.5, 546.5, 439.0),
    Segment::new(546.5, 439.0, 515.0, 414.0),
    Segment::new(515.0, 414.0, 500.0, 414.0),
    Segment::new(500.0, 414.0, 500.0, 606.5),
    Segment::new(500.0, 606.5, 520.0, 605.0),
    Segment::new(520.0, 605.0, 530.0, 597.0),
    Segment::new(530.0, 597.0, 555.0, 582.0),
    Segment::new(555.0, 582.0, 561.0, 554.0),
    Segment::new(561.0, 554.0, 621.0, 554.0),
];

/// Version 5: the final hole (golf-client/assets/final.webp, made by
/// scripts/make-final.py), measured like v1: 1 world unit is 2 photo pixels,
/// from the photo's top-left corner. A lane narrows into a ramp up into a
/// cage. Over the top of the ramp the ball can't come back; it scores by
/// where it finishes in the cage: a corner cup, the red or the white trough
/// of the logo, or anywhere else.
static HOLE_V5_OUTLINE: [Vec2; 12] = [
    Vec2::new(405.0, 988.0),
    Vec2::new(410.5, 659.0),
    Vec2::new(471.5, 592.5),
    Vec2::new(471.5, 424.0),
    Vec2::new(401.5, 424.0),
    Vec2::new(401.5, 168.0),
    Vec2::new(622.0, 168.0),
    Vec2::new(622.0, 424.0),
    Vec2::new(553.0, 424.0),
    Vec2::new(553.0, 592.5),
    Vec2::new(612.5, 659.0),
    Vec2::new(618.0, 988.0),
];

static HOLE_V5_WALLS: [Segment; 12] = [
    Segment::new(405.0, 988.0, 410.5, 659.0),
    Segment::new(410.5, 659.0, 471.5, 592.5),
    Segment::new(471.5, 592.5, 471.5, 424.0),
    Segment::new(471.5, 424.0, 401.5, 424.0),
    Segment::new(401.5, 424.0, 401.5, 168.0),
    Segment::new(401.5, 168.0, 622.0, 168.0),
    Segment::new(622.0, 168.0, 622.0, 424.0),
    Segment::new(622.0, 424.0, 553.0, 424.0),
    Segment::new(553.0, 424.0, 553.0, 592.5),
    Segment::new(553.0, 592.5, 612.5, 659.0),
    Segment::new(612.5, 659.0, 618.0, 988.0),
    Segment::new(618.0, 988.0, 405.0, 988.0),
];

/// The red trough: the bowl of the logo's P, from the end of its top arm
/// round to the end of its bottom arm, along the middle of the trough.
static HOLE_V5_RED: [Vec2; 9] = [
    Vec2::new(440.0, 211.0),
    Vec2::new(545.0, 212.5),
    Vec2::new(565.0, 220.0),
    Vec2::new(576.0, 235.0),
    Vec2::new(581.0, 257.5),
    Vec2::new(577.5, 280.0),
    Vec2::new(566.0, 296.0),
    Vec2::new(547.5, 306.5),
    Vec2::new(492.5, 308.5),
];

/// The white trough: the logo's arrow, up its stem, along to the tip, then
/// round the edges of the head.
static HOLE_V5_WHITE: [Vec2; 6] = [
    Vec2::new(452.0, 352.5),
    Vec2::new(452.0, 258.0),
    Vec2::new(548.0, 258.0),
    Vec2::new(510.0, 236.0),
    Vec2::new(510.0, 280.0),
    Vec2::new(548.0, 258.0),
];

/// The ramp up into the cage: too weak a putt rolls back down.
const HOLE_V5_RAMP: &[Slope] = &[Slope {
    min: Vec2::new(471.5, 424.0),
    max: Vec2::new(553.0, 592.5),
    accel: Vec2::new(0.0, 800.0),
}];

/// Scores by how hard each is to finish in: of putts that make it over the
/// ramp, about two thirds end in the red trough, one in eight in the white
/// arrow, under one in a hundred in a corner cup, and the rest nowhere (5).
static HOLE_V5_TARGETS: [Target; 4] = [
    Target {
        shape: TargetShape::Cup {
            center: Vec2::new(416.5, 176.5),
            radius: 8.0,
        },
        score: 1,
        label: Vec2::new(437.0, 197.0),
    },
    Target {
        shape: TargetShape::Cup {
            center: Vec2::new(605.0, 176.5),
            radius: 8.0,
        },
        score: 1,
        label: Vec2::new(584.0, 197.0),
    },
    Target {
        shape: TargetShape::Channel {
            path: &HOLE_V5_RED,
            half_width: 8.0,
            max_speed: 500.0,
        },
        score: 3,
        label: Vec2::new(495.0, 211.5),
    },
    Target {
        shape: TargetShape::Channel {
            path: &HOLE_V5_WHITE,
            half_width: 8.0,
            max_speed: 500.0,
        },
        score: 2,
        label: Vec2::new(452.0, 310.0),
    },
];

/// Version 8's logo: version 5's, shrunk to 0.7 of its size about
/// (511, 270), as scripts/make-final.py --small-logo shrinks it in the photo.
static HOLE_V8_RED: [Vec2; 9] = [
    Vec2::new(461.3, 228.7),
    Vec2::new(534.8, 229.75),
    Vec2::new(548.8, 235.0),
    Vec2::new(556.5, 245.5),
    Vec2::new(560.0, 261.25),
    Vec2::new(557.55, 277.0),
    Vec2::new(549.5, 288.2),
    Vec2::new(536.55, 295.55),
    Vec2::new(498.05, 296.95),
];

/// The arrow's stem stops at the cage's front bar in the photo.
static HOLE_V8_WHITE: [Vec2; 6] = [
    Vec2::new(469.7, 327.75),
    Vec2::new(469.7, 261.6),
    Vec2::new(536.9, 261.6),
    Vec2::new(510.3, 246.2),
    Vec2::new(510.3, 277.0),
    Vec2::new(536.9, 261.6),
];

/// Of putts aimed up the ramp that make it over, about half end nowhere
/// (5), three in ten in the red trough, one in five in the white arrow and
/// under one in a hundred in a corner cup. The troughs, narrower now, catch
/// only slower balls, the red the slowest, so a firmer putt rolls over the
/// red into the arrow.
static HOLE_V8_TARGETS: [Target; 4] = [
    Target {
        shape: TargetShape::Cup {
            center: Vec2::new(416.5, 176.5),
            radius: 8.0,
        },
        score: 1,
        label: Vec2::new(437.0, 197.0),
    },
    Target {
        shape: TargetShape::Cup {
            center: Vec2::new(605.0, 176.5),
            radius: 8.0,
        },
        score: 1,
        label: Vec2::new(584.0, 197.0),
    },
    Target {
        shape: TargetShape::Channel {
            path: &HOLE_V8_RED,
            half_width: 5.6,
            max_speed: 250.0,
        },
        score: 3,
        label: Vec2::new(499.8, 229.05),
    },
    Target {
        shape: TargetShape::Channel {
            path: &HOLE_V8_WHITE,
            half_width: 5.6,
            max_speed: 275.0,
        },
        score: 2,
        label: Vec2::new(469.7, 298.0),
    },
];

/// Version 9: version 8's targets with a narrower, slower white arrow. Of
/// putts aimed up the ramp that make it over, about half end nowhere, four in
/// ten in the red trough and one in ten in the white arrow.
static HOLE_V9_TARGETS: [Target; 4] = [
    Target {
        shape: TargetShape::Cup {
            center: Vec2::new(416.5, 176.5),
            radius: 8.0,
        },
        score: 1,
        label: Vec2::new(437.0, 197.0),
    },
    Target {
        shape: TargetShape::Cup {
            center: Vec2::new(605.0, 176.5),
            radius: 8.0,
        },
        score: 1,
        label: Vec2::new(584.0, 197.0),
    },
    Target {
        shape: TargetShape::Channel {
            path: &HOLE_V8_RED,
            half_width: 5.6,
            max_speed: 250.0,
        },
        score: 3,
        label: Vec2::new(499.8, 229.05),
    },
    Target {
        shape: TargetShape::Channel {
            path: &HOLE_V8_WHITE,
            half_width: 4.0,
            max_speed: 220.0,
        },
        score: 2,
        label: Vec2::new(469.7, 298.0),
    },
];

/// The hole with this version, whatever course it is on.
pub fn hole(version: u8) -> Option<&'static Hole> {
    HOLES.iter().find(|h| h.version == version)
}

/// Holes played in order. Challenge links name the course version.
#[derive(Debug)]
pub struct Course {
    pub version: u8,
    pub holes: &'static [&'static Hole],
}

impl Course {
    pub fn par(&self) -> u32 {
        self.holes.iter().map(|h| h.par as u32).sum()
    }
}

static COURSES: [Course; 6] = [
    // The original: the dogleg on its own. Old links still play it.
    Course {
        version: 1,
        holes: &[&HOLES[0]],
    },
    // The dogleg and the drawn windmill. Old links still play it.
    Course {
        version: 2,
        holes: &[&HOLES[0], &HOLES[1]],
    },
    // The dogleg and the windmill photo, both with the more forgiving cup.
    Course {
        version: 3,
        holes: &[&HOLES[3], &HOLES[2]],
    },
    // Then the final hole, scored by where the ball ends up in the cage.
    Course {
        version: 4,
        holes: &[&HOLES[3], &HOLES[2], &HOLES[4]],
    },
    // The same three holes, with the firmer cup on the first two and the
    // smaller logo on the last.
    Course {
        version: 5,
        holes: &[&HOLES[5], &HOLES[6], &HOLES[7]],
    },
    // The same, with a harder white arrow on the last hole.
    Course {
        version: 6,
        holes: &[&HOLES[5], &HOLES[6], &HOLES[8]],
    },
];

/// The course new games are played on.
pub const LATEST_COURSE: u8 = 6;

pub fn course(version: u8) -> Option<&'static Course> {
    COURSES.iter().find(|c| c.version == version)
}

// ---------------------------------------------------------------------------
// Shots, ball, outcome

/// One stroke, as recorded by the client and replayed by the server.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Shot {
    /// `0..ANGLE_STEPS`; 0 points right (+x), `ANGLE_STEPS / 4` points down (+y).
    pub angle: u16,
    /// `0..=255`, mapped linearly to `(power + 1) / 256 * MAX_SPEED`.
    pub power: u8,
    /// The windmill's tick when the shot was taken (`0..period`); always 0 on
    /// a hole without one.
    pub tick: u16,
}

impl Shot {
    pub const fn new(angle: u16, power: u8) -> Self {
        Self {
            angle,
            power,
            tick: 0,
        }
    }

    pub const fn timed(angle: u16, power: u8, tick: u16) -> Self {
        Self { angle, power, tick }
    }

    pub fn is_valid(self) -> bool {
        self.angle < ANGLE_STEPS
    }

    pub fn velocity(self) -> Vec2 {
        let theta = self.angle as f64 * (TAU / ANGLE_STEPS as f64);
        let speed = MAX_SPEED * (self.power as f64 + 1.0) / 256.0;
        Vec2::new(libm::cos(theta), libm::sin(theta)) * speed
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Ball {
    pub pos: Vec2,
    pub vel: Vec2,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Outcome {
    /// Shots taken, or `max_strokes + 1` if the ball was never holed.
    pub strokes: u8,
    pub holed: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SimError {
    UnknownHole,
    UnknownCourse,
    /// Shots were given for more or fewer holes than the course has.
    WrongHoleCount,
    NoShots,
    TooManyShots,
    InvalidShot,
    ShotAfterHoled,
    /// Shots ran out before the ball was holed or `max_strokes` was reached.
    Incomplete,
    /// `Sim::shoot` was called while the ball was still rolling.
    BallMoving,
}

impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let msg = match self {
            SimError::UnknownHole => "unknown hole version",
            SimError::UnknownCourse => "unknown course version",
            SimError::WrongHoleCount => "wrong number of holes for this course",
            SimError::NoShots => "no shots",
            SimError::TooManyShots => "too many shots",
            SimError::InvalidShot => "invalid shot",
            SimError::ShotAfterHoled => "shot after the ball was holed",
            SimError::Incomplete => "round not finished",
            SimError::BallMoving => "ball is still moving",
        };
        f.write_str(msg)
    }
}

impl std::error::Error for SimError {}

// ---------------------------------------------------------------------------
// Simulation

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    /// Ball at rest, waiting for a shot.
    Ready,
    Rolling,
    Holed,
    OutOfStrokes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepEvent {
    /// Nothing to simulate (ball not rolling).
    Idle,
    Rolling,
    /// Ball came to rest outside the cup.
    Stopped,
    Holed,
}

/// Step-by-step simulation. The client drives it one `step()` per tick for
/// animation; `simulate` drives the very same code to completion.
#[derive(Clone, Debug)]
pub struct Sim {
    hole: &'static Hole,
    ball: Ball,
    strokes: u8,
    phase: Phase,
    steps: u32,
    /// Hardest wall hit in the last step (see `last_impact`).
    impact: f64,
    /// Hardest windmill blade hit in the last step.
    blade_impact: f64,
    /// Windmill clock (see `Windmill`); stays 0 on holes without one.
    tick: u32,
    /// The hole's score, once finished on a hole with targets.
    score: Option<u8>,
    /// Whether the ball has dropped into a cup (and is out of sight).
    in_cup: bool,
}

impl Sim {
    pub fn new(hole: &'static Hole) -> Self {
        Self {
            hole,
            ball: Ball {
                pos: hole.tee,
                vel: Vec2::ZERO,
            },
            strokes: 0,
            phase: Phase::Ready,
            steps: 0,
            impact: 0.0,
            blade_impact: 0.0,
            tick: 0,
            score: None,
            in_cup: false,
        }
    }

    /// Whether the ball has dropped into a cup, and so is out of sight. A
    /// ball that finishes in a trough, or anywhere else, stays in view.
    pub fn in_cup(&self) -> bool {
        self.in_cup
    }

    /// Finish the hole for `score`, counting the shots before the last.
    fn finish(&mut self, score: u8) {
        let total = (self.strokes - 1).saturating_add(score);
        self.score = Some(total.min(self.hole.max_strokes + 1));
        self.phase = Phase::Holed;
    }

    /// The windmill's clock now.
    pub fn tick(&self) -> u32 {
        self.tick
    }

    /// Let the windmill turn one step while the ball isn't rolling, so the
    /// client can animate it between shots. The next shot records the tick
    /// it is taken on, so this never changes a replay.
    pub fn idle(&mut self) {
        if self.phase != Phase::Rolling
            && let Some(w) = &self.hole.windmill
        {
            self.tick = (self.tick + 1) % w.period;
        }
    }

    pub fn hole(&self) -> &'static Hole {
        self.hole
    }

    pub fn ball(&self) -> Ball {
        self.ball
    }

    pub fn strokes(&self) -> u8 {
        self.strokes
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    /// Speed into the wall, units per second, of the hardest wall hit in the
    /// last `step()`; 0 if the ball hit none. For sound only: no result
    /// depends on it.
    pub fn last_impact(&self) -> f64 {
        self.impact
    }

    /// The same for the windmill's blades, which sound different.
    pub fn last_blade_impact(&self) -> f64 {
        self.blade_impact
    }

    /// Final result, once the ball is holed or strokes ran out.
    pub fn outcome(&self) -> Option<Outcome> {
        match self.phase {
            Phase::Holed => Some(Outcome {
                strokes: self.score.unwrap_or(self.strokes),
                holed: true,
            }),
            Phase::OutOfStrokes => Some(Outcome {
                strokes: self.hole.max_strokes + 1,
                holed: false,
            }),
            Phase::Ready | Phase::Rolling => None,
        }
    }

    pub fn shoot(&mut self, shot: Shot) -> Result<(), SimError> {
        match self.phase {
            Phase::Ready => {}
            Phase::Rolling => return Err(SimError::BallMoving),
            Phase::Holed => return Err(SimError::ShotAfterHoled),
            Phase::OutOfStrokes => return Err(SimError::TooManyShots),
        }
        let tick_ok = match &self.hole.windmill {
            Some(w) => (shot.tick as u32) < w.period,
            None => shot.tick == 0,
        };
        if !shot.is_valid() || !tick_ok {
            return Err(SimError::InvalidShot);
        }
        self.tick = shot.tick as u32;
        self.ball.vel = shot.velocity();
        self.strokes += 1;
        self.phase = Phase::Rolling;
        self.steps = 0;
        Ok(())
    }

    /// Advance one fixed timestep of `DT`.
    pub fn step(&mut self) -> StepEvent {
        self.impact = 0.0;
        self.blade_impact = 0.0;
        if self.phase != Phase::Rolling {
            return StepEvent::Idle;
        }
        let ball = &mut self.ball;

        let mut on_slope = false;
        for slope in self.hole.slopes {
            if slope.contains(ball.pos) {
                ball.vel = ball.vel + slope.accel * DT;
                on_slope = true;
            }
        }

        // Friction: constant deceleration, clamped at zero.
        let speed = ball.vel.len();
        let slowed = speed - FRICTION * DT;
        ball.vel = if slowed > 0.0 {
            ball.vel * (slowed / speed)
        } else {
            Vec2::ZERO
        };

        // Over the top of the ramp before this step: the gate holds it there.
        let over_gate = self.hole.gate.as_ref().is_some_and(|g| ball.pos.y < g.y);
        ball.pos = ball.pos + ball.vel * DT;
        for wall in self.hole.walls {
            let hit = collide(ball, wall);
            if hit > self.impact {
                self.impact = hit;
            }
        }
        // A wall facing into the cage only: the ball crosses it on the way
        // up freely, and is turned back if it comes down onto it.
        if let Some(g) = &self.hole.gate
            && over_gate
            && ball.vel.y > 0.0
            && ball.pos.y > g.y - BALL_RADIUS
            && ball.pos.x > g.x0
            && ball.pos.x < g.x1
        {
            let hit = ball.vel.y;
            ball.pos = Vec2::new(ball.pos.x, g.y - BALL_RADIUS);
            ball.vel = Vec2::new(ball.vel.x, -RESTITUTION * ball.vel.y);
            if hit > self.impact {
                self.impact = hit;
            }
        }
        if let Some(w) = &self.hole.windmill {
            self.tick = (self.tick + 1) % w.period;
            for k in 0..w.blades {
                if let Some(blade) = w.blade_on_ground(self.tick, k) {
                    let moving = Vec2::new(w.blade_speed(self.tick, k), 0.0);
                    let hit = collide_moving(ball, &blade, moving);
                    if hit > self.blade_impact {
                        self.blade_impact = hit;
                    }
                }
            }
        }
        self.steps += 1;

        // Cup: captured only if slow enough for how centered the ball is,
        // otherwise it rolls over (lip-out).
        let speed = ball.vel.len();
        let r = self.hole.cup_radius;
        let dist_sq = (ball.pos - self.hole.cup).len_sq();
        if dist_sq < r * r {
            let off_center = dist_sq.sqrt() / r;
            let limit = self.hole.capture.center
                + (self.hole.capture.edge - self.hole.capture.center) * off_center;
            if speed < limit {
                ball.pos = self.hole.cup;
                ball.vel = Vec2::ZERO;
                self.phase = Phase::Holed;
                self.in_cup = true;
                return StepEvent::Holed;
            }
        }

        if let Some(t) = self
            .hole
            .targets
            .iter()
            .find(|t| t.catches(ball.pos, speed, &self.hole.capture))
        {
            ball.vel = Vec2::ZERO;
            if let TargetShape::Cup { center, .. } = t.shape {
                ball.pos = center;
                self.in_cup = true;
            }
            self.finish(t.score);
            return StepEvent::Holed;
        }

        if (speed < STOP_SPEED && !on_slope) || self.steps >= MAX_STEPS_PER_SHOT {
            ball.vel = Vec2::ZERO;
            // At rest over the top of the ramp, on no target.
            if let Some(g) = &self.hole.gate
                && ball.pos.y < g.y
            {
                self.finish(g.miss);
                return StepEvent::Stopped;
            }
            self.phase = if self.strokes >= self.hole.max_strokes {
                Phase::OutOfStrokes
            } else {
                Phase::Ready
            };
            return StepEvent::Stopped;
        }
        StepEvent::Rolling
    }

    /// Step until the ball stops or drops. Returns `Stopped`, `Holed` or `Idle`.
    pub fn run_until_rest(&mut self) -> StepEvent {
        loop {
            let event = self.step();
            if event != StepEvent::Rolling {
                return event;
            }
        }
    }
}

/// Push the ball out of a wall and reflect the velocity's normal part.
/// Returns the speed it was moving into the wall, or 0 if it wasn't.
fn collide(ball: &mut Ball, wall: &Segment) -> f64 {
    let q = wall.closest_point(ball.pos);
    let d = ball.pos - q;
    let dist_sq = d.len_sq();
    // dist_sq == 0 would mean the center is on the wall; the speed cap makes
    // that unreachable, and skipping it avoids a NaN.
    if dist_sq >= BALL_RADIUS * BALL_RADIUS || dist_sq == 0.0 {
        return 0.0;
    }
    let dist = dist_sq.sqrt();
    let n = Vec2::new(d.x / dist, d.y / dist);
    ball.pos = q + n * BALL_RADIUS;
    let vn = ball.vel.dot(n);
    if vn < 0.0 {
        ball.vel = ball.vel - n * ((1.0 + RESTITUTION) * vn);
        return -vn;
    }
    0.0
}

/// Like `collide`, for a wall moving at `wall_vel`: the bounce is worked out
/// from the ball's speed relative to the wall, so a blade sweeping into a
/// slow or resting ball knocks it on.
fn collide_moving(ball: &mut Ball, wall: &Segment, wall_vel: Vec2) -> f64 {
    let q = wall.closest_point(ball.pos);
    let d = ball.pos - q;
    let dist_sq = d.len_sq();
    if dist_sq >= BALL_RADIUS * BALL_RADIUS || dist_sq == 0.0 {
        return 0.0;
    }
    let dist = dist_sq.sqrt();
    let n = Vec2::new(d.x / dist, d.y / dist);
    ball.pos = q + n * BALL_RADIUS;
    let vn = (ball.vel - wall_vel).dot(n);
    if vn < 0.0 {
        ball.vel = ball.vel - n * ((1.0 + RESTITUTION) * vn);
        return -vn;
    }
    0.0
}

/// Replay a round of a whole course, one list of shots per hole. This is what
/// the server trusts.
pub fn simulate_course(course_version: u8, holes: &[Vec<Shot>]) -> Result<Vec<Outcome>, SimError> {
    let course = course(course_version).ok_or(SimError::UnknownCourse)?;
    if holes.len() != course.holes.len() {
        return Err(SimError::WrongHoleCount);
    }
    course
        .holes
        .iter()
        .zip(holes)
        .map(|(h, shots)| simulate(h.version, shots))
        .collect()
}

/// Replay one hole.
pub fn simulate(hole_version: u8, shots: &[Shot]) -> Result<Outcome, SimError> {
    replay(hole_version, shots)?
        .outcome()
        .ok_or(SimError::Incomplete)
}

fn replay(hole_version: u8, shots: &[Shot]) -> Result<Sim, SimError> {
    let hole = hole(hole_version).ok_or(SimError::UnknownHole)?;
    if shots.is_empty() {
        return Err(SimError::NoShots);
    }
    if shots.len() > hole.max_strokes as usize {
        return Err(SimError::TooManyShots);
    }
    let mut sim = Sim::new(hole);
    for &shot in shots {
        sim.shoot(shot)?;
        sim.run_until_rest();
    }
    Ok(sim)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bank off the top wall: the intended ace line.
    const ACE: [Shot; 1] = [Shot::new(3219, 230)];
    /// Lay up straight up the lane, then bank in.
    const TWO_PUTT: [Shot; 2] = [Shot::new(3072, 120), Shot::new(2203, 202)];
    /// Soft shot straight up the lane.
    const SHORT: Shot = Shot::new(3072, 40);

    /// FNV-1a over the exact bits of the final state.
    fn state_hash(sim: &Sim) -> u64 {
        let b = sim.ball();
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let words = [
            b.pos.x.to_bits(),
            b.pos.y.to_bits(),
            b.vel.x.to_bits(),
            b.vel.y.to_bits(),
            sim.strokes() as u64,
        ];
        for w in words {
            for byte in w.to_le_bytes() {
                h ^= byte as u64;
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        h
    }

    #[test]
    fn hole_walls_have_length() {
        for h in &HOLES {
            for w in h.walls {
                assert!(
                    (w.b - w.a).len_sq() > 0.0,
                    "zero-length wall in v{}",
                    h.version
                );
            }
        }
    }

    #[test]
    fn outline_edges_are_walls() {
        for h in &HOLES {
            let n = h.outline.len();
            for i in 0..n {
                let (a, b) = (h.outline[i], h.outline[(i + 1) % n]);
                assert!(
                    h.walls.iter().any(|w| w.a == a && w.b == b),
                    "v{}: outline edge {a:?}->{b:?} has no wall",
                    h.version
                );
            }
        }
    }

    #[test]
    fn same_input_same_output() {
        let shots = [SHORT, Shot::new(1234, 200), Shot::new(4000, 17)];
        let a = replay(1, &shots).unwrap();
        let b = replay(1, &shots).unwrap();
        assert_eq!(state_hash(&a), state_hash(&b));
    }

    /// Pins exact bits. If this fails, physics or hole v1 changed and every
    /// existing v1 link would replay differently: add a new version instead.
    /// Must also pass under wasm32.
    #[test]
    fn golden_state_hash() {
        let shots = [SHORT, Shot::new(1234, 200), Shot::new(4000, 17)];
        assert_eq!(state_hash(&replay(1, &shots).unwrap()), GOLDEN);
    }
    const GOLDEN: u64 = 7579562193456404967;

    #[test]
    fn known_ace() {
        assert_eq!(
            simulate(1, &ACE),
            Ok(Outcome {
                strokes: 1,
                holed: true
            })
        );
    }

    #[test]
    fn known_two_shot_hole() {
        assert_eq!(
            simulate(1, &TWO_PUTT),
            Ok(Outcome {
                strokes: 2,
                holed: true
            })
        );
    }

    #[test]
    fn out_of_strokes_scores_max_plus_one() {
        let shots = [SHORT; 10];
        assert_eq!(
            simulate(1, &shots),
            Ok(Outcome {
                strokes: 11,
                holed: false
            })
        );
    }

    #[test]
    fn input_errors() {
        assert_eq!(simulate(99, &ACE), Err(SimError::UnknownHole));
        assert_eq!(simulate(1, &[]), Err(SimError::NoShots));
        assert_eq!(simulate(1, &[SHORT; 11]), Err(SimError::TooManyShots));
        assert_eq!(
            simulate(1, &[Shot::new(ANGLE_STEPS, 10)]),
            Err(SimError::InvalidShot)
        );
        assert_eq!(simulate(1, &[ACE[0], SHORT]), Err(SimError::ShotAfterHoled));
        assert_eq!(simulate(1, &[SHORT]), Err(SimError::Incomplete));
    }

    // -- the windmill (hole v2) ---------------------------------------------

    fn mill() -> &'static Windmill {
        hole(2).unwrap().windmill.as_ref().unwrap()
    }

    /// Blade 0 points straight down, across the tunnel mouth, at tick 0. At
    /// an eighth of a turn the blades are at 45 degrees and the mouth is clear.
    const DOWN: u16 = 0;
    const OPEN: u16 = 120;
    /// Shot a little before blade 0 comes down: it is across the mouth by the
    /// time the ball gets there.
    const LATE: u16 = 940;

    #[test]
    fn blades_cross_the_tunnel_mouth() {
        let w = mill();
        let down = w.blade_on_ground(DOWN as u32, 0).unwrap();
        assert!(down.a.x < 500.0 && down.b.x > 500.0);
        for k in 0..w.blades {
            if let Some(b) = w.blade_on_ground(OPEN as u32, k) {
                assert!(b.b.x < 482.0 - BALL_RADIUS || b.a.x > 518.0 + BALL_RADIUS);
            }
        }
        // Blades pointing sideways or up never touch the ground.
        assert!(w.blade_on_ground(240, 0).is_none());
    }

    /// Straight up the middle into the tunnel, from just in front of it.
    fn through_the_mouth(tick: u16) -> Sim {
        let mut sim = Sim::new(hole(2).unwrap());
        sim.ball.pos = Vec2::new(500.0, 600.0);
        sim.shoot(Shot::timed(3 * ANGLE_STEPS / 4, 120, tick))
            .unwrap();
        sim.run_until_rest();
        sim
    }

    #[test]
    fn a_blade_turns_the_ball_back() {
        assert!(through_the_mouth(LATE).ball().pos.y > 486.0);
    }

    #[test]
    fn an_open_mouth_lets_it_through() {
        assert!(through_the_mouth(OPEN).ball().pos.y < 400.0);
    }

    #[test]
    fn shot_ticks_must_fit_the_hole() {
        let mut flat = Sim::new(hole(1).unwrap());
        assert_eq!(
            flat.shoot(Shot::timed(3072, 40, 5)),
            Err(SimError::InvalidShot)
        );
        let mut mill = Sim::new(hole(2).unwrap());
        assert_eq!(
            mill.shoot(Shot::timed(3072, 40, 960)),
            Err(SimError::InvalidShot)
        );
        assert_eq!(mill.shoot(Shot::timed(3072, 40, 959)), Ok(()));
    }

    /// A ball left at rest anywhere in the tunnel rolls out the back.
    #[test]
    fn nothing_stops_in_the_tunnel() {
        let h = hole(2).unwrap();
        for y in [404.0, 430.0, 460.0, 478.0] {
            let mut sim = Sim::new(h);
            sim.ball.pos = Vec2::new(500.0, y);
            sim.shoot(Shot::timed(1024, 0, 0)).unwrap(); // a nudge toward the tee
            sim.run_until_rest();
            assert!(sim.ball().pos.y < 376.0, "from {y}: {:?}", sim.ball().pos);
        }
    }

    /// A moving blade must not knock the ball through a wall in one step.
    #[test]
    fn blades_cannot_make_the_ball_tunnel() {
        for h in &HOLES {
            if let Some(w) = &h.windmill {
                let fastest = MAX_SPEED + (1.0 + RESTITUTION) * w.max_blade_speed();
                assert!(fastest * DT < BALL_RADIUS, "v{}: {fastest}", h.version);
            }
        }
    }

    /// A putt turned back by a blade counts as a blade hit (for the sound),
    /// not a wall hit.
    #[test]
    fn blade_hits_are_told_apart() {
        let mut sim = Sim::new(hole(2).unwrap());
        sim.ball.pos = Vec2::new(500.0, 600.0);
        sim.shoot(Shot::timed(3 * ANGLE_STEPS / 4, 120, LATE))
            .unwrap();
        let (mut blade, mut wall) = (0.0f64, 0.0f64);
        while sim.step() == StepEvent::Rolling {
            blade = blade.max(sim.last_blade_impact());
            wall = wall.max(sim.last_impact());
        }
        assert!(blade > 100.0, "{blade}");
        assert_eq!(wall, 0.0);
    }

    #[test]
    fn idling_turns_the_sails_only_at_rest() {
        let mut flat = Sim::new(hole(1).unwrap());
        flat.idle();
        assert_eq!(flat.tick(), 0);
        let mut mill = Sim::new(hole(2).unwrap());
        for _ in 0..961 {
            mill.idle();
        }
        assert_eq!(mill.tick(), 1);
    }

    /// Pins exact bits for the windmill hole, as `golden_state_hash` does
    /// for v1.
    #[test]
    fn golden_windmill_hash() {
        let shots = [
            Shot::timed(3050, 200, 0),
            Shot::timed(3100, 150, 333),
            Shot::timed(2900, 90, 700),
        ];
        let mut sim = Sim::new(hole(2).unwrap());
        for s in shots {
            if sim.shoot(s).is_err() {
                break;
            }
            sim.run_until_rest();
        }
        assert_eq!(state_hash(&sim), GOLDEN_WINDMILL);
    }
    const GOLDEN_WINDMILL: u64 = 8958927198460403377;

    /// Through the tunnel between blades and straight in.
    #[test]
    fn known_windmill_ace() {
        assert_eq!(
            simulate(2, &[Shot::timed(3100, 160, 120)]),
            Ok(Outcome {
                strokes: 1,
                holed: true
            })
        );
        // The same putt a moment later meets a blade.
        assert_ne!(
            simulate(2, &[Shot::timed(3099, 190, 0)]).map(|o| o.strokes),
            Ok(1)
        );
    }

    // -- the windmill photo (hole v3) ---------------------------------------

    fn photo_mill() -> &'static Windmill {
        hole(3).unwrap().windmill.as_ref().unwrap()
    }

    #[test]
    fn photo_blades_cross_the_tunnel_mouth() {
        let w = photo_mill();
        let down = w.blade_on_ground(0, 0).unwrap();
        assert!(down.a.x < 470.0 + BALL_RADIUS && down.b.x > 500.0 - BALL_RADIUS);
        // An eighth of a turn on, the mouth is clear.
        for k in 0..w.blades {
            if let Some(b) = w.blade_on_ground(w.period / 8, k) {
                assert!(b.b.x < 470.0 - BALL_RADIUS || b.a.x > 500.0 + BALL_RADIUS);
            }
        }
    }

    /// Straight up the tunnel from the tee and in, between the sails; the
    /// same putt meets a sail when taken a little later.
    #[test]
    fn known_photo_windmill_ace() {
        let ace = |tick| simulate(3, &[Shot::timed(3117, 155, tick)]).map(|o| o.strokes);
        assert_eq!(ace(0), Ok(1));
        assert_ne!(ace(240), Ok(1));
    }

    /// The ball is out of sight inside the mill, under its roof, or in the
    /// tunnel. Points in the house blocks either side are unreachable.
    fn hidden_in_photo_mill(p: Vec2) -> bool {
        p.x > 470.0 && p.x < 500.0 && p.y > 400.0 && p.y < 606.5
    }

    #[test]
    fn nothing_stops_in_the_photo_tunnel() {
        let h = hole(3).unwrap();
        for y in [420.0, 480.0, 540.0, 600.0] {
            let mut sim = Sim::new(h);
            sim.ball.pos = Vec2::new(485.0, y);
            sim.shoot(Shot::timed(1024, 0, 360)).unwrap(); // a nudge toward the tee
            sim.run_until_rest();
            let p = sim.ball().pos;
            assert!(p.y < 400.0 - BALL_RADIUS, "from {y}: {p:?}");
        }
    }

    #[test]
    fn ball_never_ends_hidden_in_the_photo_mill() {
        let h = hole(3).unwrap();
        for a in (0..ANGLE_STEPS).step_by(53) {
            for tick in [0, 150, 375, 900] {
                let mut sim = Sim::new(h);
                sim.shoot(Shot::timed(a, 255, tick)).unwrap();
                sim.run_until_rest();
                let p = sim.ball().pos;
                assert!(!hidden_in_photo_mill(p), "angle {a} tick {tick}: {p:?}");
                // Never inside the house blocks either: between the beam's
                // back and front, outside the tunnel.
                let in_beam = p.y > 494.0 && p.y < 554.0 && !(p.x > 470.0 && p.x < 500.0);
                assert!(!in_beam, "angle {a} tick {tick}: {p:?}");
            }
        }
    }

    /// Pins exact bits for the windmill photo, as `golden_state_hash` does
    /// for v1.
    #[test]
    fn golden_photo_windmill_hash() {
        let shots = [
            Shot::timed(3050, 200, 0),
            Shot::timed(3100, 150, 333),
            Shot::timed(2900, 90, 700),
        ];
        let mut sim = Sim::new(hole(3).unwrap());
        for s in shots {
            if sim.shoot(s).is_err() {
                break;
            }
            sim.run_until_rest();
        }
        assert_eq!(state_hash(&sim), GOLDEN_PHOTO_WINDMILL);
    }
    const GOLDEN_PHOTO_WINDMILL: u64 = 4456500934332102586;

    // -- the final hole (v5) ------------------------------------------------

    fn final_hole() -> &'static Hole {
        hole(5).unwrap()
    }

    /// Where a single putt from the tee finishes, if it gets over the ramp:
    /// the target's index, or None for nowhere.
    fn final_putt(angle: u16, power: u8) -> Option<(Option<usize>, u8)> {
        let h = final_hole();
        let mut sim = Sim::new(h);
        sim.shoot(Shot::new(angle, power)).unwrap();
        sim.run_until_rest();
        let o = sim.outcome()?;
        let p = sim.ball().pos;
        let t = h.targets.iter().position(|t| t.catches(p, 0.0, &h.capture));
        Some((t, o.strokes))
    }

    #[test]
    fn a_weak_putt_rolls_back_down_the_ramp() {
        let h = final_hole();
        let mut sim = Sim::new(h);
        sim.shoot(Shot::new(3072, 150)).unwrap();
        assert_eq!(sim.run_until_rest(), StepEvent::Stopped);
        assert_eq!(sim.phase(), Phase::Ready);
        assert!(sim.ball().pos.y > 592.5, "{:?}", sim.ball().pos);
    }

    #[test]
    fn over_the_ramp_there_is_no_way_back() {
        let h = final_hole();
        // Just over the top, rolling hard back down.
        let mut sim = Sim::new(h);
        sim.ball.pos = Vec2::new(512.0, 420.0);
        sim.shoot(Shot::new(ANGLE_STEPS / 4, 255)).unwrap();
        sim.run_until_rest();
        assert!(sim.ball().pos.y < 424.0, "{:?}", sim.ball().pos);
        assert!(sim.outcome().is_some());
    }

    #[test]
    fn each_target_scores_its_value() {
        let h = final_hole();
        let scores: Vec<u8> = h.targets.iter().map(|t| t.score).collect();
        assert_eq!(scores, [1, 1, 3, 2]);
        // A ball set down slowly on each target finishes there for its score.
        let spots = [
            Vec2::new(416.5, 176.5),
            Vec2::new(605.0, 176.5),
            Vec2::new(495.0, 211.5),
            Vec2::new(452.0, 310.0),
        ];
        for (spot, want) in spots.iter().zip(scores) {
            let mut sim = Sim::new(h);
            sim.ball.pos = *spot;
            sim.shoot(Shot::new(0, 0)).unwrap();
            assert_eq!(sim.run_until_rest(), StepEvent::Holed);
            assert_eq!(sim.outcome().unwrap().strokes, want, "{spot:?}");
        }
    }

    #[test]
    fn missing_every_target_scores_five() {
        let miss = (2900..3250u16)
            .step_by(7)
            .flat_map(|a| (120..=255u8).step_by(3).map(move |p| (a, p)))
            .find_map(|(a, p)| match final_putt(a, p) {
                Some((None, strokes)) => Some(strokes),
                _ => None,
            });
        assert_eq!(miss, Some(5));
    }

    #[test]
    fn putts_that_rolled_back_count() {
        let h = final_hole();
        let mut sim = Sim::new(h);
        sim.ball.pos = Vec2::new(512.0, 620.0);
        sim.shoot(Shot::new(3072, 20)).unwrap(); // up the ramp and back
        sim.run_until_rest();
        assert_eq!(sim.phase(), Phase::Ready);
        sim.ball.pos = Vec2::new(416.5, 176.5);
        sim.shoot(Shot::new(0, 0)).unwrap();
        sim.run_until_rest();
        assert_eq!(sim.outcome().unwrap().strokes, 2);
    }

    #[test]
    fn known_final_hole_in_one() {
        let ace = (2900..3250u16)
            .flat_map(|a| (120..=255u8).map(move |p| (a, p)))
            .find(|&(a, p)| matches!(final_putt(a, p), Some((Some(0 | 1), 1))));
        assert!(ace.is_some());
    }

    #[test]
    fn courses_play_their_holes_in_order() {
        let two = vec![Shot::new(3072, 120), Shot::new(2203, 202)];
        let one_hole = [two];
        assert_eq!(
            simulate_course(1, &one_hole),
            Ok(vec![Outcome {
                strokes: 2,
                holed: true
            }])
        );
        assert_eq!(simulate_course(2, &one_hole), Err(SimError::WrongHoleCount));
        assert_eq!(simulate_course(9, &one_hole), Err(SimError::UnknownCourse));
        assert_eq!(course(LATEST_COURSE).unwrap().holes.len(), 3);
    }

    /// Course 5 is course 4 with the firmer cup: same holes otherwise, and a
    /// ball rolling across the cup's middle at 700 drops only into the easy
    /// cup.
    #[test]
    fn firm_cup_turns_away_fast_balls() {
        let (old, new) = (course(4).unwrap(), course(5).unwrap());
        for (o, n) in old.holes.iter().zip(new.holes) {
            assert_eq!(
                (o.tee, o.cup, o.cup_radius, o.par),
                (n.tee, n.cup, n.cup_radius, n.par)
            );
            assert!(core::ptr::eq(o.walls, n.walls) && core::ptr::eq(o.outline, n.outline));
            assert_eq!(o.windmill.is_some(), n.windmill.is_some());
        }
        let drops = |h: &'static Hole, speed: f64| {
            let mut sim = Sim::new(h);
            sim.ball = Ball {
                pos: h.cup - Vec2::new(h.cup_radius + BALL_RADIUS, 0.0),
                vel: Vec2::new(speed, 0.0),
            };
            sim.phase = Phase::Rolling;
            // Only on this pass: a lip-out could still roll back in later.
            (0..20).any(|_| sim.step() == StepEvent::Holed)
        };
        for (easy, firm) in [(4, 6), (3, 7)] {
            let (easy, firm) = (hole(easy).unwrap(), hole(firm).unwrap());
            assert!(drops(easy, 700.0) && !drops(firm, 700.0));
            assert!(drops(firm, 500.0));
        }
    }

    /// On the final hole with the smaller logo, one aim can be played into
    /// the white arrow, the red trough or nowhere, by power alone.
    #[test]
    fn small_logo_targets_can_each_be_aimed_for() {
        assert!(core::ptr::eq(course(5).unwrap().holes[2], hole(8).unwrap()));
        let ends = |power| simulate(8, &[Shot::new(3048, power)]).unwrap().strokes;
        assert_eq!(ends(194), 5); // just over the ramp: nowhere
        assert_eq!(ends(209), 2); // the white arrow
        assert_eq!(ends(230), 3); // the red trough, from the back wall
    }

    /// Course 6's white arrow takes a narrower band of power: a little
    /// firmer than just over the ramp, and a little firmer again is red.
    #[test]
    fn harder_white_arrow_still_takes_aim() {
        assert!(core::ptr::eq(course(6).unwrap().holes[2], hole(9).unwrap()));
        let ends = |power| simulate(9, &[Shot::new(3048, power)]).unwrap().strokes;
        assert_eq!(ends(194), 5);
        assert_eq!(ends(208), 2);
        assert_eq!(ends(214), 3);
    }

    #[test]
    fn cannot_shoot_while_rolling() {
        let mut sim = Sim::new(hole(1).unwrap());
        sim.shoot(SHORT).unwrap();
        assert_eq!(sim.shoot(SHORT), Err(SimError::BallMoving));
    }

    /// Putt straight up from 150 below the cup, `offset` to the side of its
    /// center, with a clear path. True if the ball drops on its first pass.
    fn drops_on_first_pass(power: u8) -> bool {
        drops_off_center(power, 0.0)
    }

    fn drops_off_center(power: u8, offset: f64) -> bool {
        let h = hole(1).unwrap();
        let mut sim = Sim::new(h);
        sim.ball.pos = Vec2::new(h.cup.x + offset, h.cup.y + 150.0);
        sim.shoot(Shot::new(3 * ANGLE_STEPS / 4, power)).unwrap();
        loop {
            match sim.step() {
                StepEvent::Holed => return true,
                StepEvent::Rolling if sim.ball.pos.y > h.cup.y - h.cup_radius => {}
                _ => return false,
            }
        }
    }

    #[test]
    fn gentle_putt_drops() {
        assert!(drops_on_first_pass(82));
    }

    #[test]
    fn fast_putt_lips_out() {
        assert!(!drops_on_first_pass(255));
    }

    /// Power whose speed over the cup's center is about `speed`.
    fn power_for_speed_at_cup(speed: f64) -> u8 {
        let launch = (speed * speed + 2.0 * FRICTION * 150.0).sqrt();
        (launch / MAX_SPEED * 256.0 - 1.0).round() as u8
    }

    #[test]
    fn firm_centered_putt_drops() {
        assert!(drops_on_first_pass(power_for_speed_at_cup(420.0)));
    }

    #[test]
    fn same_putt_lips_out_off_center() {
        let p = power_for_speed_at_cup(420.0);
        assert!(!drops_off_center(p, 8.0));
    }

    #[test]
    fn ball_stays_inside_course() {
        // Many hard shots: the ball must never leave the course's bounding box.
        for h in &HOLES {
            let (mut lo, mut hi) = (h.outline[0], h.outline[0]);
            for v in h.outline {
                lo = Vec2::new(lo.x.min(v.x), lo.y.min(v.y));
                hi = Vec2::new(hi.x.max(v.x), hi.y.max(v.y));
            }
            for a in (0..ANGLE_STEPS).step_by(37) {
                let mut sim = Sim::new(h);
                sim.shoot(Shot::timed(
                    a,
                    255,
                    a % 2 * 50 * h.windmill.is_some() as u16,
                ))
                .unwrap();
                while sim.step() == StepEvent::Rolling {
                    let p = sim.ball().pos;
                    assert!(
                        p.x > lo.x && p.x < hi.x && p.y > lo.y && p.y < hi.y,
                        "v{}: escaped at angle {a}: {p:?}",
                        h.version
                    );
                }
            }
        }
    }

    #[test]
    fn ball_never_ends_inside_the_windmill_house() {
        // Shots of every angle and timing come to rest on the floor: never
        // inside the house blocks either side of the tunnel.
        let h = hole(2).unwrap();
        for a in (0..ANGLE_STEPS).step_by(53) {
            for tick in [0, 100, 250, 600] {
                let mut sim = Sim::new(h);
                sim.shoot(Shot::timed(a, 255, tick)).unwrap();
                sim.run_until_rest();
                let p = sim.ball().pos;
                // Under the roof or in the tunnel, the ball would be out of
                // sight; the tunnel's slope must carry it out the back.
                let hidden = p.y > 376.0 && p.y < 486.0 && p.x > 440.0 && p.x < 560.0;
                assert!(!hidden, "angle {a} tick {tick}: {p:?}");
            }
        }
    }
}
