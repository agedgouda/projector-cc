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
//! them changes the result of old links. The golden test guards against that.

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
pub const CAPTURE_SPEED_CENTER: f64 = 500.0;
pub const CAPTURE_SPEED_EDGE: f64 = 250.0;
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
    /// Closed course boundary, for drawing the floor. Its edges are walls.
    pub outline: &'static [Vec2],
    pub walls: &'static [Segment],
    /// Not holed after this many shots: score is `max_strokes + 1`.
    pub max_strokes: u8,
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

static HOLES: [Hole; 1] = [Hole {
    version: 1,
    par: 2,
    tee: Vec2::new(473.5, 821.5),
    cup: Vec2::new(688.0, 245.0),
    cup_radius: 10.0,
    outline: &HOLE_V1_OUTLINE,
    walls: &HOLE_V1_WALLS,
    max_strokes: 10,
}];

/// The hole new games are played on.
pub const LATEST_HOLE: u8 = 1;

pub fn hole(version: u8) -> Option<&'static Hole> {
    HOLES.iter().find(|h| h.version == version)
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
}

impl Shot {
    pub const fn new(angle: u16, power: u8) -> Self {
        Self { angle, power }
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

    /// Final result, once the ball is holed or strokes ran out.
    pub fn outcome(&self) -> Option<Outcome> {
        match self.phase {
            Phase::Holed => Some(Outcome {
                strokes: self.strokes,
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
        if !shot.is_valid() {
            return Err(SimError::InvalidShot);
        }
        self.ball.vel = shot.velocity();
        self.strokes += 1;
        self.phase = Phase::Rolling;
        self.steps = 0;
        Ok(())
    }

    /// Advance one fixed timestep of `DT`.
    pub fn step(&mut self) -> StepEvent {
        self.impact = 0.0;
        if self.phase != Phase::Rolling {
            return StepEvent::Idle;
        }
        let ball = &mut self.ball;

        // Friction: constant deceleration, clamped at zero.
        let speed = ball.vel.len();
        let slowed = speed - FRICTION * DT;
        ball.vel = if slowed > 0.0 {
            ball.vel * (slowed / speed)
        } else {
            Vec2::ZERO
        };

        ball.pos = ball.pos + ball.vel * DT;
        for wall in self.hole.walls {
            let hit = collide(ball, wall);
            if hit > self.impact {
                self.impact = hit;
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
            let limit =
                CAPTURE_SPEED_CENTER + (CAPTURE_SPEED_EDGE - CAPTURE_SPEED_CENTER) * off_center;
            if speed < limit {
                ball.pos = self.hole.cup;
                ball.vel = Vec2::ZERO;
                self.phase = Phase::Holed;
                return StepEvent::Holed;
            }
        }

        if speed < STOP_SPEED || self.steps >= MAX_STEPS_PER_SHOT {
            ball.vel = Vec2::ZERO;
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

/// Replay a full round. This is what the server trusts.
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
        let h = hole(1).unwrap();
        let (mut lo, mut hi) = (h.outline[0], h.outline[0]);
        for v in h.outline {
            lo = Vec2::new(lo.x.min(v.x), lo.y.min(v.y));
            hi = Vec2::new(hi.x.max(v.x), hi.y.max(v.y));
        }
        for a in (0..ANGLE_STEPS).step_by(37) {
            let mut sim = Sim::new(h);
            sim.shoot(Shot::new(a, 255)).unwrap();
            while sim.step() == StepEvent::Rolling {
                let p = sim.ball().pos;
                assert!(
                    p.x > lo.x && p.x < hi.x && p.y > lo.y && p.y < hi.y,
                    "escaped at angle {a}: {p:?}"
                );
            }
        }
    }
}
