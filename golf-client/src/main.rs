//! Native/WASM game client: draws the hole, turns drag gestures into shots and
//! animates the ball with golf-core's fixed-step `Sim`.
//!
//! Float math here (atan2, scaling, drawing) does not need to be deterministic:
//! a shot is quantized to integers before it reaches the simulation, and those
//! integers are what gets recorded and replayed by the server.

mod course;
mod page;

use course::{Scenery, WALL_THICKNESS};
use golf_core::{self as golf, Outcome, Phase, Shot, Sim, StepEvent};
use macroquad::prelude::*;

/// Drag distance (in world units) that gives full power.
const MAX_DRAG: f32 = 220.0;
/// Drags shorter than this (world units) are ignored, so a tap doesn't shoot.
const MIN_DRAG: f32 = 4.0;
/// Upper bound on physics steps per frame, so a long frame can't stall.
const MAX_STEPS_PER_FRAME: u32 = 32;
/// Wall hits slower than this (units per second) make no sound, so a ball
/// rolling along a wall doesn't buzz.
const WALL_SOUND_MIN: f64 = 20.0;
/// Wall hit speed that gives the loudest knock.
const WALL_SOUND_MAX: f64 = 900.0;
/// Pause after the round ends before the result screen, so the drop is seen.
const RESULT_DELAY: f64 = 0.6;
/// Pause after a hole that isn't the last, before the next one appears.
const NEXT_HOLE_DELAY: f64 = 1.4;
/// How long the "Hole 2" banner shows at the start of a hole.
const BANNER_TIME: f64 = 1.6;
/// On the final hole, how long after the drop the crowd reacts.
const REACTION_DELAY: f64 = 0.35;
/// And how long the reaction plays before the score card comes up.
const REACTION_TIME: f64 = 2.2;
/// Speed of a ball running along a trough to its drain, units per second.
const TROUGH_SPEED: f32 = 140.0;
/// How hard a miss rolls back down the cage floor to the hill, units/s².
const MISS_ACCEL: f32 = 420.0;
/// The ball shrinks out of sight over this much of the end of its exit.
const DROP_SHRINK: f32 = 8.0;

const SCREEN_MARGIN: f32 = 12.0;
const HUD_HEIGHT: f32 = 44.0;
const CLUB_NAME: &str = "Project Console Country Club";

/// Fills any part of the screen the photo doesn't reach.
const BG: Color = Color::new(0.16, 0.11, 0.08, 1.0);
/// The HUD sits on a dark band over the photo.
const HUD_BAND: Color = Color::new(0.0, 0.0, 0.0, 0.45);
const HUD_TEXT: Color = WHITE;
const HUD_DIM: Color = Color::new(1.0, 1.0, 1.0, 0.82);
const SHADOW: Color = Color::new(0.0, 0.0, 0.0, 0.28);
/// The red of the photo's flag.
const FLAG: Color = Color::new(0.84, 0.25, 0.22, 1.0);
/// Behind the score on each target of the final hole.
const TARGET_BADGE: Color = Color::new(0.08, 0.10, 0.09, 0.85);
const OVERLAY: Color = Color::new(0.06, 0.12, 0.09, 0.78);
const DIM_TEXT: Color = Color::new(1.0, 1.0, 1.0, 0.75);

fn window_conf() -> Conf {
    Conf {
        window_title: "Minigolf".to_owned(),
        window_width: 450,
        window_height: 900,
        high_dpi: true,
        sample_count: 4,
        ..Default::default()
    }
}

// ---------------------------------------------------------------------------
// Shared drawing helpers

type P = (f32, f32);

fn pt(v: golf::Vec2) -> P {
    (v.x as f32, v.y as f32)
}

fn bounds(hole: &golf::Hole) -> (P, P) {
    let mut min = (f32::MAX, f32::MAX);
    let mut max = (f32::MIN, f32::MIN);
    for &v in hole.outline {
        let p = pt(v);
        min = (min.0.min(p.0), min.1.min(p.1));
        max = (max.0.max(p.0), max.1.max(p.1));
    }
    let t = WALL_THICKNESS;
    ((min.0 - t, min.1 - t), (max.0 + t, max.1 + t))
}

// ---------------------------------------------------------------------------
// View

/// Maps world coordinates to screen pixels, fitting the course to the window.
struct View {
    scale: f32,
    origin: P,
    min: P,
    /// Text scale, so the HUD reads well on both phones and desktops.
    ui: f32,
}

impl View {
    fn fit(hole: &golf::Hole) -> Self {
        let (min, max) = bounds(hole);
        let (w, h) = (max.0 - min.0, max.1 - min.1);
        let ui = (screen_width().min(screen_height() * 0.6) / 450.0).clamp(0.8, 2.0);
        let hud = HUD_HEIGHT * ui;
        let avail_w = screen_width() - 2.0 * SCREEN_MARGIN;
        let avail_h = screen_height() - 2.0 * SCREEN_MARGIN - hud;
        let scale = (avail_w / w).min(avail_h / h);
        let origin = (
            (screen_width() - w * scale) / 2.0,
            hud + SCREEN_MARGIN + (avail_h - h * scale) / 2.0,
        );
        Self {
            scale,
            origin,
            min,
            ui,
        }
    }

    fn at(&self, p: P) -> macroquad::math::Vec2 {
        vec2(
            self.origin.0 + (p.0 - self.min.0) * self.scale,
            self.origin.1 + (p.1 - self.min.1) * self.scale,
        )
    }

    fn world(&self, v: golf::Vec2) -> macroquad::math::Vec2 {
        self.at(pt(v))
    }
}

// ---------------------------------------------------------------------------
// Input

/// Pull-back aiming: the ball goes opposite to the drag. Returns the quantized
/// shot and the drag fraction (0..1, about the fraction of max roll distance),
/// or `None` for a drag too short to count.
fn drag_to_shot(start: P, end: P, scale: f32) -> Option<(Shot, f32)> {
    let dx = (start.0 - end.0) / scale;
    let dy = (start.1 - end.1) / scale;
    let len = dx.hypot(dy);
    if len < MIN_DRAG {
        return None;
    }
    // Like stretching a band: each extra bit of pull adds less power than the
    // last, so the aim line grows quickly at first and stiffens toward full.
    let t = (len / MAX_DRAG).min(1.0);
    let frac = 1.0 - (1.0 - t) * (1.0 - t);
    let steps = golf::ANGLE_STEPS as f32;
    let angle = ((dy.atan2(dx) / std::f32::consts::TAU * steps).round() as i32)
        .rem_euclid(golf::ANGLE_STEPS as i32) as u16;
    // Roll distance grows with speed squared, so take the square root: drag
    // length then maps to roll distance, and short putts get fine control.
    // Speed is (power + 1) / 256 of max in golf-core.
    let power = (frac.sqrt() * 256.0 - 1.0).round().clamp(0.0, 255.0) as u8;
    Some((Shot::new(angle, power), frac))
}

/// Green at low power, through yellow, to red at full power.
fn power_color(frac: f32) -> Color {
    let f = frac.clamp(0.0, 1.0);
    if f < 0.5 {
        Color::new(0.35 + 1.2 * f, 0.90, 0.35, 1.0)
    } else {
        Color::new(0.95, 0.90 - 1.2 * (f - 0.5), 0.30, 1.0)
    }
}

/// Golf name for a result, e.g. "Birdie!".
fn score_name(par: u8, o: Outcome) -> String {
    if !o.holed {
        return "Out of strokes".to_owned();
    }
    if o.strokes == 1 {
        return "Hole in one!".to_owned();
    }
    match o.strokes as i32 - par as i32 {
        ..=-3 => "Albatross!".to_owned(),
        -2 => "Eagle!".to_owned(),
        -1 => "Birdie!".to_owned(),
        0 => "Par".to_owned(),
        1 => "Bogey".to_owned(),
        2 => "Double bogey".to_owned(),
        3 => "Triple bogey".to_owned(),
        n => format!("+{n}"),
    }
}

fn plural(n: u32, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}

/// Headline for a finished round. A one-hole course keeps golf's names
/// ("Birdie!"); over several holes the total is against par.
fn round_title(pars: &[u8], outcomes: &[Outcome]) -> String {
    if let ([par], [o]) = (pars, outcomes) {
        return score_name(*par, *o);
    }
    if outcomes.iter().any(|o| !o.holed) {
        return "Out of strokes".to_owned();
    }
    let aces = outcomes.iter().filter(|o| o.strokes == 1).count();
    if aces == 1 {
        return "Hole in one!".to_owned();
    }
    if aces > 1 {
        return format!("{aces} holes in one!");
    }
    let par: i32 = pars.iter().map(|&p| p as i32).sum();
    let strokes: i32 = outcomes.iter().map(|o| o.strokes as i32).sum();
    match strokes - par {
        0 => "Even par".to_owned(),
        d if d < 0 => format!("{} under par", -d),
        d => format!("{d} over par"),
    }
}

// ---------------------------------------------------------------------------
// Text

/// Playfair Display, cut down to ASCII and renamed (see scripts/make-fonts.py
/// and assets/fonts/OFL.txt). Built into the WASM: about 22 KB with brotli.
struct Fonts {
    regular: Font,
    bold: Font,
    logo: Texture2D,
}

impl Fonts {
    fn load() -> Self {
        let load = |bytes: &[u8]| load_ttf_font_from_bytes(bytes).expect("bundled font is valid");
        Self {
            regular: load(include_bytes!("../assets/fonts/GolfSerif-Regular.ttf")),
            bold: load(include_bytes!("../assets/fonts/GolfSerif-Bold.ttf")),
            logo: {
                // 160x160 raw RGBA (made from logo.png), so no image decoder
                // is needed in the WASM build.
                let t = Texture2D::from_rgba8(160, 160, include_bytes!("../assets/logo.rgba"));
                t.set_filter(FilterMode::Linear);
                t
            },
        }
    }
}

/// Glyphs are rasterized at the screen's real pixel density so text stays
/// sharp on phones, then scaled back to layout units.
fn text_params(font: &Font, size: f32, color: Color) -> TextParams<'_> {
    let dpi = screen_dpi_scale();
    TextParams {
        font: Some(font),
        font_size: (size * dpi).round() as u16,
        font_scale: 1.0 / dpi,
        color,
        ..Default::default()
    }
}

fn text_width(font: &Font, text: &str, size: f32) -> f32 {
    let p = text_params(font, size, WHITE);
    measure_text(text, p.font, p.font_size, p.font_scale).width
}

fn draw_label(font: &Font, text: &str, x: f32, y: f32, size: f32, color: Color) {
    draw_text_ex(text, x, y, text_params(font, size, color));
}

fn draw_centered(font: &Font, text: &str, y: f32, size: f32, color: Color) {
    let x = (screen_width() - text_width(font, text, size)) / 2.0;
    draw_label(font, text, x, y, size, color);
}

/// Each target's score, on a dark badge where golf-core puts its label.
fn draw_target_scores(view: &View, fonts: &Fonts, hole: &golf::Hole) {
    // The hole at the end of each trough that the ball drains into.
    let dr = (golf::BALL_RADIUS as f32 + 1.0) * view.scale;
    for d in drain_points(hole) {
        let c = view.at(d);
        draw_circle(c.x, c.y, dr, Color::new(0.05, 0.05, 0.05, 0.85));
        draw_circle_lines(
            c.x,
            c.y,
            dr,
            0.8 * view.scale,
            Color::new(1.0, 1.0, 1.0, 0.35),
        );
    }
    let r = 9.0 * view.scale;
    let size = 14.0 * view.scale;
    for t in hole.targets {
        let c = view.world(t.label);
        draw_circle(c.x + 0.15 * r, c.y + 0.25 * r, r, SHADOW);
        draw_circle(c.x, c.y, r, TARGET_BADGE);
        draw_circle_lines(c.x, c.y, r, 1.2 * view.scale, WHITE);
        let text = t.score.to_string();
        let w = text_width(&fonts.bold, &text, size);
        draw_label(
            &fonts.bold,
            &text,
            c.x - w / 2.0,
            c.y + size * 0.36,
            size,
            WHITE,
        );
    }
}

// ---------------------------------------------------------------------------
// Leaving the final hole's cage
//
// The sim scores a ball the moment it settles in a trough or comes to rest
// on the cage floor. Only after that, and for show alone, the ball runs on:
// along its trough into the drain at the end, or back down the cage floor to
// fall behind the hill at the top of the ramp. Nothing here changes a score.

/// Where a trough drains: its end, which is also anywhere else the path
/// passes through that point (the white arrow's path ends back at its tip).
fn trough_drains(path: &[golf::Vec2]) -> Vec<usize> {
    let end = path[path.len() - 1];
    (0..path.len()).filter(|&i| path[i] == end).collect()
}

/// Every trough drain on a hole, for drawing.
fn drain_points(hole: &golf::Hole) -> Vec<P> {
    let mut out = Vec::new();
    for t in hole.targets {
        if let golf::TargetShape::Channel { path, .. } = t.shape {
            out.push(pt(path[path.len() - 1]));
        }
    }
    out
}

fn dist(a: P, b: P) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn path_len(path: &[P]) -> f32 {
    path.windows(2).map(|w| dist(w[0], w[1])).sum()
}

/// The ball's run from where it settled in a trough to the trough's drain.
fn trough_exit(hole: &golf::Hole, ball: P) -> Option<Vec<P>> {
    let mut best: Option<(f32, Vec<P>)> = None;
    for t in hole.targets {
        let golf::TargetShape::Channel { path, .. } = t.shape else {
            continue;
        };
        for i in 0..path.len() - 1 {
            let seg = golf::Segment::new(path[i].x, path[i].y, path[i + 1].x, path[i + 1].y);
            let q = pt(seg.closest_point(golf::Vec2::new(ball.0 as f64, ball.1 as f64)));
            let off = dist(q, ball);
            for d in trough_drains(path) {
                // Walk the path's corners from this segment toward the drain.
                let corners: Vec<usize> = if d > i {
                    (i + 1..=d).collect()
                } else {
                    (d..=i).rev().collect()
                };
                let mut run = vec![ball, q];
                run.extend(corners.iter().map(|&k| pt(path[k])));
                // Rank by how far off the path, then by distance to go.
                let cost = off * 100.0 + path_len(&run);
                if best.as_ref().is_none_or(|(c, _)| cost < *c) {
                    best = Some((cost, run));
                }
            }
        }
    }
    best.map(|(_, run)| run)
}

/// A miss rolls back toward the cage's open side and drops behind the hill
/// at the top of the ramp, just inside the gate.
fn miss_exit(gate: &golf::Gate, ball: P) -> Vec<P> {
    let r = golf::BALL_RADIUS as f32;
    let x = ball
        .0
        .clamp(gate.x0 as f32 + 2.0 * r, gate.x1 as f32 - 2.0 * r);
    vec![ball, (x, gate.y as f32 - r)]
}

struct Exit {
    path: Vec<P>,
    started: f64,
    /// Speed at the start, and how fast it picks up, along the path.
    speed: f32,
    accel: f32,
    /// What the crowd does once the ball has dropped.
    reaction: page::Sound,
    /// When the ball dropped out of sight.
    dropped_at: Option<f64>,
    reacted: bool,
}

impl Exit {
    fn new(path: Vec<P>, speed: f32, accel: f32, reaction: page::Sound) -> Self {
        Self {
            path,
            started: get_time(),
            speed,
            accel,
            reaction,
            dropped_at: None,
            reacted: false,
        }
    }

    /// Already in a cup: just the crowd to come.
    fn dropped(reaction: page::Sound) -> Self {
        let now = get_time();
        Self {
            path: Vec::new(),
            started: now,
            speed: 0.0,
            accel: 0.0,
            reaction,
            dropped_at: Some(now),
            reacted: false,
        }
    }

    fn travelled(&self) -> f32 {
        let t = (get_time() - self.started) as f32;
        self.speed * t + 0.5 * self.accel * t * t
    }

    /// Where the ball is now along its path, and how far it still has to go.
    fn ball(&self) -> (P, f32) {
        let mut s = self.travelled();
        let left = (path_len(&self.path) - s).max(0.0);
        for w in self.path.windows(2) {
            let l = dist(w[0], w[1]);
            if s <= l && l > 0.0 {
                let f = s / l;
                return (
                    (
                        w[0].0 + (w[1].0 - w[0].0) * f,
                        w[0].1 + (w[1].1 - w[0].1) * f,
                    ),
                    left,
                );
            }
            s -= l;
        }
        (*self.path.last().unwrap_or(&(0.0, 0.0)), 0.0)
    }

    /// Drop the ball at the end of its run, then set the crowd off.
    fn update(&mut self) {
        let now = get_time();
        if self.dropped_at.is_none() && self.travelled() >= path_len(&self.path) {
            self.dropped_at = Some(now);
            page::sound(page::Sound::Cup, 1.0);
        }
        if let Some(t) = self.dropped_at
            && !self.reacted
            && now - t >= REACTION_DELAY
        {
            self.reacted = true;
            page::sound(self.reaction, 1.0);
        }
    }

    /// Seconds since the crowd reacted, once it has.
    fn since_reaction(&self) -> Option<f64> {
        self.dropped_at
            .filter(|_| self.reacted)
            .map(|t| get_time() - t - REACTION_DELAY)
    }
}

// ---------------------------------------------------------------------------
// Game

/// One player's shots and results.
struct Card {
    /// Shots, one list per hole.
    shots: Vec<Vec<Shot>>,
    /// Results of the holes finished.
    outcomes: Vec<Outcome>,
}

/// A live game against a friend on another device. Each hole, one player
/// plays it out while the other watches, then they swap; who starts
/// alternates hole by hole. The server checks the same order (live.rs).
struct Live {
    /// This player's seat: 0 made the game, 1 joined it.
    me: usize,
    names: [String; 2],
}

struct Game {
    course: &'static golf::Course,
    /// Index of the hole being played.
    hole: usize,
    /// Which of the hole's players is up: 0 for the first, 1 for the second.
    turn: usize,
    sim: Sim,
    /// A card per player, in seat order: one alone, two in a live game.
    cards: Vec<Card>,
    live: Option<Live>,
    accumulator: f32,
    /// Real time not yet turned into windmill steps between shots.
    idle_accumulator: f32,
    drag_start: Option<P>,
    /// When the current hole ended.
    hole_done_at: Option<f64>,
    /// When the current hole started, for its banner.
    hole_started_at: f64,
    /// The ball's way out of the final hole's cage, once it has scored.
    exit: Option<Exit>,
    /// The page has been given this round.
    reported: bool,
}

impl Game {
    /// A round of the given course, or the latest if this build doesn't have it.
    fn new(course_version: u8) -> Self {
        Self::with_live(course_version, None)
    }

    /// A live game, with both players in.
    fn live(start: page::LiveStart) -> Self {
        let live = Live {
            me: start.me,
            names: start.names,
        };
        Self::with_live(start.course_version, Some(live))
    }

    fn with_live(course_version: u8, live: Option<Live>) -> Self {
        let course = golf::course(course_version)
            .or_else(|| golf::course(golf::LATEST_COURSE))
            .expect("latest course exists");
        let players = if live.is_some() { 2 } else { 1 };
        let cards = (0..players)
            .map(|_| Card {
                shots: vec![Vec::new(); course.holes.len()],
                outcomes: Vec::new(),
            })
            .collect();
        Self {
            course,
            hole: 0,
            turn: 0,
            sim: Sim::new(course.holes[0]),
            cards,
            live,
            accumulator: 0.0,
            idle_accumulator: 0.0,
            drag_start: None,
            hole_done_at: None,
            hole_started_at: get_time(),
            exit: None,
            reported: false,
        }
    }

    fn restart(&mut self) {
        *self = Game::new(self.course.version);
    }

    fn last_hole(&self) -> bool {
        self.hole + 1 == self.course.holes.len()
    }

    /// The seat playing now. In a live game seat 0 starts the first hole,
    /// seat 1 the second, and so on.
    fn player(&self) -> usize {
        (self.hole + self.turn) % self.cards.len()
    }

    /// The last player on the last hole is up: the round ends with them.
    fn last_turn(&self) -> bool {
        self.last_hole() && self.turn + 1 == self.cards.len()
    }

    /// Whether this device plays the ball now, rather than watching.
    fn my_turn(&self) -> bool {
        self.live.as_ref().is_none_or(|l| l.me == self.player())
    }

    /// Replay at once the shots played before this page opened the game,
    /// such as after a reload, so it carries on where it was.
    fn catch_up(&mut self) {
        while let Some(s) = page::live_take_shot(true) {
            let p = self.player();
            if s.seat != p || self.sim.shoot(s.shot).is_err() {
                continue; // can't happen: the server checked the order
            }
            self.sim.run_until_rest();
            self.cards[p].shots[self.hole].push(s.shot);
            if let Some(o) = self.sim.outcome() {
                self.cards[p].outcomes.push(o);
                if self.last_turn() {
                    // Over already: straight to the score card.
                    self.hole_done_at = Some(get_time() - RESULT_DELAY);
                    return;
                }
                self.next_turn();
            }
        }
    }

    /// Time since the hole ended, less the crowd's moment on the final
    /// hole, so the next hole or the score card waits for it.
    fn since_hole_done(&self) -> Option<f64> {
        let wait = if self.exit.is_some() {
            REACTION_TIME
        } else {
            0.0
        };
        self.hole_done_at.map(|t| get_time() - t - wait)
    }

    fn showing_result(&self) -> bool {
        self.last_turn() && self.since_hole_done().is_some_and(|t| t >= RESULT_DELAY)
    }

    fn update(&mut self, view: &View, dt: f32) {
        // R restarts natively; on the web the page's "Play again" does, so the
        // game never restarts behind an open result screen.
        let r_key = !page::HAS_PAGE && is_key_pressed(KeyCode::R);
        if r_key || page::take_restart() {
            self.restart();
            return;
        }

        let hole_before = self.hole;
        let tick_before = self.sim.tick();
        self.step_phase(view, dt);
        self.squeak_windmill(hole_before, tick_before);
    }

    /// The axle squeaks twice a turn, each time the sails pass a half turn.
    fn squeak_windmill(&self, hole_before: usize, tick_before: u32) {
        let Some(w) = &self.sim.hole().windmill else {
            return;
        };
        if self.hole != hole_before {
            return;
        }
        let half = (w.period / 2).max(1);
        if tick_before / half != self.sim.tick() / half {
            page::sound(page::Sound::Squeak, 1.0);
        }
    }

    fn step_phase(&mut self, view: &View, dt: f32) {
        match self.sim.phase() {
            Phase::Ready => {
                self.turn_windmill(dt);
                if self.my_turn() {
                    self.handle_aim(view);
                } else {
                    self.drag_start = None;
                    self.watch_shot();
                }
            }
            Phase::Rolling => self.advance(dt),
            Phase::Holed | Phase::OutOfStrokes => {
                self.turn_windmill(dt);
                if let Some(exit) = &mut self.exit {
                    exit.update();
                    if exit.since_reaction().is_none() {
                        return;
                    }
                }
                self.finish_hole_once();
                if !self.last_turn() {
                    if self.since_hole_done().is_some_and(|t| t >= NEXT_HOLE_DELAY) {
                        self.next_turn();
                    }
                } else if self.showing_result() {
                    self.report_once();
                    // Native: tap to play again. On the web the page's
                    // "Play again" button does it (see take_restart).
                    if !page::HAS_PAGE && is_mouse_button_pressed(MouseButton::Left) {
                        self.restart();
                    }
                }
            }
        }
    }

    /// Keep the windmill turning in real time while the ball is still.
    fn turn_windmill(&mut self, dt: f32) {
        self.idle_accumulator += dt;
        let dt_step = golf::DT as f32;
        let mut n = 0;
        while self.idle_accumulator >= dt_step && n < MAX_STEPS_PER_FRAME {
            self.idle_accumulator -= dt_step;
            self.sim.idle();
            n += 1;
        }
        if n == MAX_STEPS_PER_FRAME {
            self.idle_accumulator = 0.0;
        }
    }

    fn handle_aim(&mut self, view: &View) {
        // macroquad maps touches to the mouse by default, so this covers mobile.
        if is_mouse_button_pressed(MouseButton::Left) {
            self.drag_start = Some(mouse_position());
        }
        if is_mouse_button_released(MouseButton::Left)
            && let Some(start) = self.drag_start.take()
            && let Some((shot, frac)) = drag_to_shot(start, mouse_position(), view.scale)
        {
            // Record where the sails are, so the server sees the same timing.
            let shot = Shot::timed(shot.angle, shot.power, self.sim.tick() as u16);
            if self.live.is_some() {
                let index = self.cards[self.player()].shots[self.hole].len();
                page::live_shot(self.hole, index, shot);
            }
            self.play(shot, frac);
        }
    }

    /// The other player's next shot, once it comes from the server.
    fn watch_shot(&mut self) {
        if let Some(s) = page::live_take_shot(false)
            && s.seat == self.player()
        {
            // Their drag fraction, from the power (see drag_to_shot).
            let frac = ((s.shot.power as f32 + 1.0) / 256.0).powi(2);
            self.play(s.shot, frac);
        }
    }

    fn play(&mut self, shot: Shot, frac: f32) {
        if self.sim.shoot(shot).is_err() {
            return;
        }
        page::sound(page::Sound::Putt, frac);
        let p = self.player();
        self.cards[p].shots[self.hole].push(shot);
        self.accumulator = 0.0;
    }

    /// Run as many fixed steps as real time allows. Rendering speed never
    /// changes the result, only how fast the animation plays.
    fn advance(&mut self, dt: f32) {
        self.accumulator += dt;
        let dt_step = golf::DT as f32;
        let mut n = 0;
        while self.accumulator >= dt_step && n < MAX_STEPS_PER_FRAME {
            self.accumulator -= dt_step;
            n += 1;
            let event = self.sim.step();
            let impact = self.sim.last_impact();
            if impact > WALL_SOUND_MIN {
                page::sound(page::Sound::Wall, (impact / WALL_SOUND_MAX).min(1.0) as f32);
            }
            let blade = self.sim.last_blade_impact();
            if blade > WALL_SOUND_MIN {
                page::sound(page::Sound::Blade, (blade / WALL_SOUND_MAX).min(1.0) as f32);
            }
            if event == StepEvent::Holed && self.sim.in_cup() {
                page::sound(page::Sound::Cup, 1.0);
            }
            if event != StepEvent::Rolling && self.sim.phase() == Phase::Holed {
                self.exit = self.cage_exit(event);
            }
            if event != StepEvent::Rolling {
                self.accumulator = 0.0;
                self.idle_accumulator = 0.0;
                break;
            }
        }
        if n == MAX_STEPS_PER_FRAME {
            // Falling behind: drop the backlog rather than spiral.
            self.accumulator = 0.0;
        }
    }

    /// On a hole scored by targets, how the ball leaves the cage: into a
    /// corner cup to cheers, down a trough's drain to clapping, or back
    /// behind the hill to a sad trombone.
    fn cage_exit(&self, event: StepEvent) -> Option<Exit> {
        let hole = self.sim.hole();
        let gate = hole.gate.as_ref()?;
        let ball = pt(self.sim.ball().pos);
        if self.sim.in_cup() {
            Some(Exit::dropped(page::Sound::Cheer))
        } else if event == StepEvent::Stopped {
            // Came to rest over the ramp on no target.
            Some(Exit::new(
                miss_exit(gate, ball),
                0.0,
                MISS_ACCEL,
                page::Sound::Trombone,
            ))
        } else {
            trough_exit(hole, ball).map(|run| Exit::new(run, TROUGH_SPEED, 0.0, page::Sound::Clap))
        }
    }

    /// Record the hole's result and when it ended, so the drop is seen
    /// before the next hole or the result.
    fn finish_hole_once(&mut self) {
        if self.hole_done_at.is_none() {
            self.hole_done_at = Some(get_time());
            let p = self.player();
            self.cards[p]
                .outcomes
                .push(self.sim.outcome().expect("hole is over"));
        }
    }

    /// The next player on this hole, or the next hole.
    fn next_turn(&mut self) {
        self.turn += 1;
        if self.turn == self.cards.len() {
            self.turn = 0;
            self.hole += 1;
        }
        self.sim = Sim::new(self.course.holes[self.hole]);
        self.drag_start = None;
        self.hole_done_at = None;
        self.hole_started_at = get_time();
        self.exit = None;
        self.accumulator = 0.0;
        self.idle_accumulator = 0.0;
    }

    fn pars(&self) -> Vec<u8> {
        self.course.holes.iter().map(|h| h.par).collect()
    }

    /// Hand the finished round to the page, which sends it to the server.
    fn report_once(&mut self) {
        if self.reported {
            return;
        }
        self.reported = true;
        if let Some(live) = &self.live {
            let players: Vec<(&str, &[Outcome])> = live
                .names
                .iter()
                .zip(&self.cards)
                .map(|(n, c)| (n.as_str(), c.outcomes.as_slice()))
                .collect();
            page::round_over(&page::live_json(
                self.course.version,
                &self.pars(),
                live.me,
                &players,
            ));
            return;
        }
        let (title, detail, good) = self.result_text();
        let card = &self.cards[0];
        let holes: Vec<page::HoleResult> = self
            .course
            .holes
            .iter()
            .zip(&card.shots)
            .zip(&card.outcomes)
            .map(|((h, shots), &outcome)| page::HoleResult {
                par: h.par,
                shots,
                outcome,
            })
            .collect();
        page::round_over(&page::round_json(
            self.course.version,
            &holes,
            &title,
            &detail,
            good,
        ));
    }

    /// Headline, score line, and whether it's a good score (par or better).
    fn result_text(&self) -> (String, String, bool) {
        let outcomes = &self.cards[0].outcomes;
        let par = self.course.par();
        let strokes: u32 = outcomes.iter().map(|o| o.strokes as u32).sum();
        let holed = outcomes.iter().all(|o| o.holed);
        let title = round_title(&self.pars(), outcomes);
        let detail = if holed {
            format!("{} - par {par}", plural(strokes, "stroke"))
        } else {
            format!("Scored {strokes}")
        };
        (title, detail, holed && strokes <= par)
    }

    // -- drawing -----------------------------------------------------------

    fn draw(&self, view: &View, fonts: &Fonts, scenery: &Scenery) {
        clear_background(BG);
        let hole = self.sim.hole();
        scenery.draw_ground(view, hole);
        draw_target_scores(view, fonts, hole);
        self.draw_ball(view);
        scenery.draw_over(view, hole, self.sim.tick());
        self.draw_aim(view);
        self.draw_hud(view, fonts);
        self.draw_turn(view, fonts);
        self.draw_banner(view, fonts);
        // On the web the page draws the result over the game.
        if self.showing_result() && !page::HAS_PAGE {
            self.draw_result(view, fonts);
        }
    }

    fn draw_ball(&self, view: &View) {
        if self.sim.in_cup() {
            return;
        }
        let (pos, shrink) = match &self.exit {
            Some(e) if e.dropped_at.is_some() => return,
            Some(e) => {
                let (p, left) = e.ball();
                (p, (left / DROP_SHRINK).min(1.0))
            }
            None => (pt(self.sim.ball().pos), 1.0),
        };
        let b = view.at(pos);
        let r = golf::BALL_RADIUS as f32 * view.scale * (0.4 + 0.6 * shrink);
        draw_circle(b.x + 0.3 * r, b.y + 0.45 * r, r, SHADOW);
        draw_circle(b.x, b.y, r, WHITE);
        draw_circle(
            b.x - 0.3 * r,
            b.y - 0.3 * r,
            0.3 * r,
            Color::new(1.0, 1.0, 1.0, 0.9),
        );
    }

    /// Dotted aim line in the quantized shot's direction, colored by power.
    fn draw_aim(&self, view: &View) {
        let Some(start) = self.drag_start else { return };
        if self.sim.phase() != Phase::Ready {
            return;
        }
        let Some((shot, frac)) = drag_to_shot(start, mouse_position(), view.scale) else {
            return;
        };
        let v = shot.velocity();
        let len = v.len() as f32;
        let dir = (v.x as f32 / len, v.y as f32 / len);
        let ball = pt(self.sim.ball().pos);
        let color = power_color(frac);
        let reach = 20.0 + 120.0 * frac;
        let mut d = 12.0;
        while d <= reach {
            let p = view.at((ball.0 + dir.0 * d, ball.1 + dir.1 * d));
            let fade = 1.0 - 0.5 * d / reach;
            draw_circle(p.x, p.y, 2.5 * view.scale, Color { a: fade, ..color });
            d += 10.0;
        }

        // Power bar under the HUD.
        let w = screen_width() * 0.5;
        let x = (screen_width() - w) / 2.0;
        let y = HUD_HEIGHT * view.ui - 6.0;
        draw_rectangle(x, y, w, 4.0 * view.ui, Color::new(1.0, 1.0, 1.0, 0.2));
        draw_rectangle(x, y, w * frac, 4.0 * view.ui, color);
    }

    fn draw_hud(&self, view: &View, fonts: &Fonts) {
        draw_rectangle(
            0.0,
            0.0,
            screen_width(),
            HUD_HEIGHT * view.ui + SCREEN_MARGIN,
            HUD_BAND,
        );
        let size = 24.0 * view.ui;
        let y = SCREEN_MARGIN + size * 0.95;
        let par = if self.course.holes.len() > 1 {
            format!("Hole {}  Par {}", self.hole + 1, self.sim.hole().par)
        } else {
            format!("Par {}", self.sim.hole().par)
        };
        draw_label(&fonts.regular, &par, SCREEN_MARGIN + 4.0, y, size, HUD_DIM);
        // Once a hole with targets is over, its score, not the shots taken.
        let shown = self.sim.outcome().map_or(self.sim.strokes(), |o| o.strokes);
        let strokes = format!("Strokes {shown}");
        let strokes_w = text_width(&fonts.bold, &strokes, size);
        let x = screen_width() - SCREEN_MARGIN - 4.0 - strokes_w;
        draw_label(&fonts.bold, &strokes, x, y, size, HUD_TEXT);

        // Club name and logo, centered, shrunk to fit between the side labels.
        let par_w = text_width(&fonts.regular, &par, size);
        let side = SCREEN_MARGIN + 4.0 + par_w.max(strokes_w) + 10.0 * view.ui;
        let room = screen_width() - 2.0 * side;
        let full = 24.0 * view.ui;
        let measure = |s: f32| text_width(&fonts.bold, CLUB_NAME, s) + s * 0.35 + s * 1.3;
        let s = full.min(full * room / measure(full)).max(1.0);
        let logo = s * 1.3;
        let x = (screen_width() - measure(s)) / 2.0;
        let mid = y - size * 0.33; // same middle line as the side labels
        draw_label(&fonts.bold, CLUB_NAME, x, mid + s * 0.33, s, HUD_TEXT);
        draw_texture_ex(
            &fonts.logo,
            x + measure(s) - logo,
            mid - logo / 2.0,
            WHITE,
            DrawTextureParams {
                dest_size: Some(vec2(logo, logo)),
                ..Default::default()
            },
        );
    }

    /// In a live game, whose go it is: "Your turn", or the other player's.
    fn whose_turn(&self) -> Option<String> {
        let live = self.live.as_ref()?;
        Some(if self.my_turn() {
            "Your turn".to_owned()
        } else {
            format!("{}'s turn", live.names[self.player()])
        })
    }

    /// In a live game, a band along the bottom saying whose go it is, and
    /// if the other player has closed the game.
    fn draw_turn(&self, view: &View, fonts: &Fonts) {
        let (Some(live), Some(turn)) = (&self.live, self.whose_turn()) else {
            return;
        };
        if self.showing_result() {
            return;
        }
        let them = &live.names[1 - live.me];
        let text = if page::live_away() {
            format!("{turn} - {them} has left, waiting for them to come back")
        } else if !self.my_turn() && self.sim.phase() == Phase::Ready {
            format!("Waiting for {them} to putt")
        } else {
            turn
        };
        let ui = view.ui;
        let mut size = 20.0 * ui;
        let room = screen_width() - 2.0 * SCREEN_MARGIN;
        size = size.min(size * room / text_width(&fonts.bold, &text, size));
        let h = 36.0 * ui;
        let top = screen_height() - h;
        draw_rectangle(0.0, top, screen_width(), h, HUD_BAND);
        draw_centered(
            &fonts.bold,
            &text,
            top + h / 2.0 + size * 0.33,
            size,
            HUD_TEXT,
        );
    }

    /// "Hole 2 / Par 2" across the middle as each hole of a longer course
    /// starts, fading out. In a live game, also whose turn it is.
    fn draw_banner(&self, view: &View, fonts: &Fonts) {
        if self.course.holes.len() < 2 && self.live.is_none() {
            return;
        }
        let t = get_time() - self.hole_started_at;
        if t >= BANNER_TIME {
            return;
        }
        let fade = (((BANNER_TIME - t) / 0.4).min(1.0)) as f32;
        let ui = view.ui;
        let cy = screen_height() * 0.45;
        draw_rectangle(
            0.0,
            cy - 56.0 * ui,
            screen_width(),
            92.0 * ui,
            Color::new(0.0, 0.0, 0.0, 0.45 * fade),
        );
        let title = format!("Hole {}", self.hole + 1);
        draw_centered(
            &fonts.bold,
            &title,
            cy,
            46.0 * ui,
            Color { a: fade, ..WHITE },
        );
        let mut par = format!("Par {}", self.sim.hole().par);
        if let Some(turn) = self.whose_turn() {
            par = format!("{par} - {turn}");
        }
        draw_centered(
            &fonts.regular,
            &par,
            cy + 28.0 * ui,
            22.0 * ui,
            Color {
                a: 0.8 * fade,
                ..WHITE
            },
        );
    }

    fn draw_result(&self, view: &View, fonts: &Fonts) {
        let (title, detail, good) = self.result_text();
        draw_rectangle(0.0, 0.0, screen_width(), screen_height(), OVERLAY);

        let ui = view.ui;
        let cy = screen_height() * 0.42;
        let title_color = if good { FLAG } else { WHITE };
        draw_centered(&fonts.bold, &title, cy, 56.0 * ui, title_color);
        draw_centered(&fonts.regular, &detail, cy + 46.0 * ui, 26.0 * ui, DIM_TEXT);
        draw_centered(
            &fonts.regular,
            "Tap to play again",
            cy + 120.0 * ui,
            22.0 * ui,
            DIM_TEXT,
        );
    }
}

#[macroquad::main(window_conf)]
async fn main() {
    let fonts = Fonts::load();
    let scenery = Scenery::new();
    let mut game = Game::new(page::challenge_course().unwrap_or(golf::LATEST_COURSE));
    loop {
        // A live game starts once the page has both players in.
        if let Some(start) = page::live_start() {
            game = Game::live(start);
            game.catch_up();
        }
        // Refit every frame so window resizes and phone rotation just work.
        let view = View::fit(game.sim.hole());
        game.update(&view, get_frame_time());
        game.draw(&view, &fonts, &scenery);
        next_frame().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_maps_to_quantized_shot() {
        // Drag straight down: ball goes straight up (angle 3/4 turn).
        let (shot, frac) = drag_to_shot((0.0, 0.0), (0.0, MAX_DRAG / 2.0), 1.0).unwrap();
        assert_eq!(shot.angle, 3 * golf::ANGLE_STEPS / 4);
        assert_eq!(frac, 0.75); // half the pull gives three quarters
        assert_eq!(shot.power, 221); // sqrt(0.75) * 256 - 1

        // Drag left past full power: ball goes right (angle 0), power clamps.
        let (shot, _) = drag_to_shot((0.0, 0.0), (-500.0, 0.0), 1.0).unwrap();
        assert_eq!(shot, Shot::new(0, 255));
    }

    #[test]
    fn pulling_gets_harder_the_further_you_go() {
        let frac = |d: f32| drag_to_shot((0.0, 0.0), (0.0, d), 1.0).unwrap().1;
        let mut last_gain = f32::MAX;
        for i in 1..10 {
            let d = MAX_DRAG * i as f32 / 10.0;
            let gain = frac(d + 10.0) - frac(d);
            assert!(gain > 0.0 && gain < last_gain, "at {d}: {gain}");
            last_gain = gain;
        }
        assert_eq!(frac(MAX_DRAG), 1.0);
    }

    #[test]
    fn roll_distance_follows_the_aim_line() {
        // On open ground, roll distance is proportional to the drag fraction
        // (the aim line's length), so the line shows how far the ball goes.
        let roll = |d: f32| {
            let (shot, frac) = drag_to_shot((0.0, 0.0), (0.0, d), 1.0).unwrap();
            let v = shot.velocity().len();
            (v * v / (2.0 * golf::FRICTION), frac as f64)
        };
        let (a, fa) = roll(30.0);
        let (b, fb) = roll(90.0);
        let ratio = (a / b) / (fa / fb);
        assert!((ratio - 1.0).abs() < 0.03, "ratio {ratio}");
    }

    #[test]
    fn troughs_run_to_their_drains() {
        let h = golf::hole(5).unwrap();
        let end = |b: P| *trough_exit(h, b).unwrap().last().unwrap();
        // Red: along the top arm, round the bowl, out the bottom arm.
        assert_eq!(end((500.0, 212.0)), (492.5, 308.5));
        // White: up the stem to the arrow's tip, or round its head to it.
        assert_eq!(end((452.0, 330.0)), (548.0, 258.0));
        assert_eq!(end((510.0, 270.0)), (548.0, 258.0));
        // A miss drops just inside the gate, between the ramp's sides.
        let g = h.gate.as_ref().unwrap();
        let (x, y) = *miss_exit(g, (410.0, 200.0)).last().unwrap();
        assert!(x > g.x0 as f32 && x < g.x1 as f32 && y < g.y as f32);
    }

    #[test]
    fn tiny_drag_is_ignored() {
        assert!(drag_to_shot((0.0, 0.0), (1.0, 1.0), 1.0).is_none());
    }

    #[test]
    fn score_names() {
        let o = |strokes, holed| Outcome { strokes, holed };
        assert_eq!(score_name(2, o(1, true)), "Hole in one!");
        assert_eq!(score_name(2, o(2, true)), "Par");
        assert_eq!(score_name(2, o(3, true)), "Bogey");
        assert_eq!(score_name(3, o(2, true)), "Birdie!");
        assert_eq!(score_name(2, o(7, true)), "+5");
        assert_eq!(score_name(2, o(11, false)), "Out of strokes");
    }

    #[test]
    fn round_titles() {
        let o = |strokes, holed| Outcome { strokes, holed };
        assert_eq!(round_title(&[2], &[o(3, true)]), "Bogey");
        assert_eq!(round_title(&[2, 2], &[o(2, true), o(2, true)]), "Even par");
        assert_eq!(
            round_title(&[2, 2], &[o(2, true), o(4, true)]),
            "2 over par"
        );
        assert_eq!(
            round_title(&[2, 3], &[o(2, true), o(2, true)]),
            "1 under par"
        );
        assert_eq!(
            round_title(&[2, 2], &[o(1, true), o(3, true)]),
            "Hole in one!"
        );
        assert_eq!(
            round_title(&[2, 2], &[o(1, true), o(1, true)]),
            "2 holes in one!"
        );
        assert_eq!(
            round_title(&[2, 2], &[o(1, true), o(11, false)]),
            "Out of strokes"
        );
    }
}
