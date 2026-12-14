//! The web page around the game. In the browser, the page shows the result,
//! talks to the server and shares links (see web/index.html); the game only
//! hands it the finished round and waits to be told to play again. Native
//! builds have no page: they show their own result screen.

/// One played hole, for the page.
pub struct HoleResult<'a> {
    pub par: u8,
    pub shots: &'a [golf_core::Shot],
    pub outcome: golf_core::Outcome,
}

/// A finished round, as JSON for the page: each hole's shots for the server
/// to replay and its score for the card, plus the text the game shows.
pub fn round_json(
    course_version: u8,
    holes: &[HoleResult],
    title: &str,
    detail: &str,
    good: bool,
) -> String {
    let holes_json: Vec<String> = holes
        .iter()
        .map(|h| {
            let shots: Vec<String> = h
                .shots
                .iter()
                .map(|s| format!("[{},{},{}]", s.angle, s.power, s.tick))
                .collect();
            format!(
                r#"{{"par":{},"strokes":{},"holed":{},"shots":[{}]}}"#,
                h.par,
                h.outcome.strokes,
                h.outcome.holed,
                shots.join(",")
            )
        })
        .collect();
    let par: u32 = holes.iter().map(|h| h.par as u32).sum();
    let strokes: u32 = holes.iter().map(|h| h.outcome.strokes as u32).sum();
    let holed = holes.iter().all(|h| h.outcome.holed);
    format!(
        r#"{{"course_version":{course_version},"par":{par},"strokes":{strokes},"holed":{holed},"holes":[{}],"title":"{}","detail":"{}","good":{good}}}"#,
        holes_json.join(","),
        json_escape(title),
        json_escape(detail),
    )
}

/// A finished live game, as JSON for the page: each player's name and
/// score per hole, in seat order, and which seat is this player's.
pub fn live_json(
    course_version: u8,
    pars: &[u8],
    me: usize,
    players: &[(&str, &[golf_core::Outcome])],
) -> String {
    let list = |xs: Vec<String>| xs.join(",");
    let players_json: Vec<String> = players
        .iter()
        .map(|(name, outcomes)| {
            format!(
                r#"{{"name":"{}","strokes":[{}],"holed":{}}}"#,
                json_escape(name),
                list(outcomes.iter().map(|o| o.strokes.to_string()).collect()),
                outcomes.iter().all(|o| o.holed),
            )
        })
        .collect();
    format!(
        r#"{{"live":true,"course_version":{course_version},"me":{me},"pars":[{}],"players":[{}]}}"#,
        list(pars.iter().map(u8::to_string).collect()),
        players_json.join(","),
    )
}

/// A shot from the live game's event stream.
pub struct LiveShot {
    pub seat: usize,
    pub shot: golf_core::Shot,
}

/// The page has both players in a live game, and the game should start.
pub struct LiveStart {
    /// This player's seat.
    pub me: usize,
    pub course_version: u8,
    pub names: [String; 2],
}

fn json_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

#[cfg(target_arch = "wasm32")]
mod imp {
    #[link(wasm_import_module = "env")]
    unsafe extern "C" {
        fn golf_page_course_version() -> u32;
        fn golf_page_round_over(json: *const u8, len: u32);
        fn golf_page_take_restart() -> u32;
        fn golf_page_sound(kind: u32, strength: f32);
        fn golf_page_live_start() -> u32;
        fn golf_page_live_name(seat: u32, buf: *mut u8, cap: u32) -> u32;
        fn golf_page_live_take_shot(out: *mut u32, caught_up_only: u32) -> u32;
        fn golf_page_live_shot(hole: u32, index: u32, angle: u32, power: u32, tick: u32);
        fn golf_page_live_away() -> u32;
    }

    /// The page shows the result screen.
    pub const HAS_PAGE: bool = true;

    /// The course a challenge link was played on, if this is one.
    pub fn challenge_course() -> Option<u8> {
        let v = unsafe { golf_page_course_version() };
        u8::try_from(v).ok().filter(|&v| v != 0)
    }

    pub fn round_over(json: &str) {
        unsafe { golf_page_round_over(json.as_ptr(), json.len() as u32) }
    }

    /// True once after the player taps "Play again" on the page.
    pub fn take_restart() -> bool {
        unsafe { golf_page_take_restart() != 0 }
    }

    /// Play a sound (see `Sound`) at a strength from 0 to 1.
    pub fn sound(kind: super::Sound, strength: f32) {
        unsafe { golf_page_sound(kind as u32, strength) }
    }

    /// Once both players are in a live game: who this player is.
    pub fn live_start() -> Option<super::LiveStart> {
        let seat = unsafe { golf_page_live_start() };
        if seat == 0 {
            return None;
        }
        let name = |s: u32| {
            let mut buf = [0u8; 64];
            let n = unsafe { golf_page_live_name(s, buf.as_mut_ptr(), buf.len() as u32) };
            String::from_utf8_lossy(&buf[..(n as usize).min(buf.len())]).into_owned()
        };
        Some(super::LiveStart {
            me: seat as usize - 1,
            course_version: challenge_course().unwrap_or(golf_core::LATEST_COURSE),
            names: [name(0), name(1)],
        })
    }

    /// The next shot from the game's stream, if one has come. With
    /// `caught_up_only`, only shots played before this page opened the game,
    /// for replaying at once.
    pub fn live_take_shot(caught_up_only: bool) -> Option<super::LiveShot> {
        let mut out = [0u32; 4];
        let got = unsafe { golf_page_live_take_shot(out.as_mut_ptr(), caught_up_only as u32) };
        (got != 0).then(|| super::LiveShot {
            seat: out[0] as usize,
            shot: golf_core::Shot::timed(out[1] as u16, out[2] as u8, out[3] as u16),
        })
    }

    /// Send this player's shot, the `index`th on `hole`, to the server.
    pub fn live_shot(hole: usize, index: usize, shot: golf_core::Shot) {
        unsafe {
            golf_page_live_shot(
                hole as u32,
                index as u32,
                shot.angle as u32,
                shot.power as u32,
                shot.tick as u32,
            )
        }
    }

    /// The other player has closed the game.
    pub fn live_away() -> bool {
        unsafe { golf_page_live_away() != 0 }
    }

    /// miniquad checks each JS plugin has a matching export like this.
    #[unsafe(no_mangle)]
    pub extern "C" fn golf_page_crate_version() -> u32 {
        1
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    pub const HAS_PAGE: bool = false;

    pub fn challenge_course() -> Option<u8> {
        None
    }

    /// No server here: print the round so it can be checked by hand.
    pub fn round_over(json: &str) {
        println!("{json}");
    }

    pub fn take_restart() -> bool {
        false
    }

    /// Native builds are silent.
    pub fn sound(_kind: super::Sound, _strength: f32) {}

    /// Live games need the page.
    pub fn live_start() -> Option<super::LiveStart> {
        None
    }

    pub fn live_take_shot(_caught_up_only: bool) -> Option<super::LiveShot> {
        None
    }

    pub fn live_shot(_hole: usize, _index: usize, _shot: golf_core::Shot) {}

    pub fn live_away() -> bool {
        false
    }
}

pub use imp::*;

/// Sounds the page synthesizes (web/index.html). The numbers are the wire
/// values the page's `golf_page_sound` switches on.
#[derive(Clone, Copy)]
pub enum Sound {
    /// Putter hits the ball; strength is the shot's power.
    Putt = 1,
    /// Ball hits the concrete edging; strength is how hard.
    Wall = 2,
    /// Ball drops into the cup.
    Cup = 3,
    /// Ball hits a windmill blade; strength is how hard.
    Blade = 4,
    /// The windmill's axle creaks as the sails come round.
    Squeak = 5,
    /// Final hole, into a corner cup: the crowd cheers.
    Cheer = 6,
    /// Final hole, down a trough: clapping.
    Clap = 7,
    /// Final hole, missed everything: a sad trombone.
    Trombone = 8,
}

#[cfg(test)]
mod tests {
    use super::*;
    use golf_core::{Outcome, Shot};

    #[test]
    fn round_json_has_each_hole() {
        let hole1 = [Shot::new(3072, 120), Shot::new(2203, 202)];
        let hole2 = [Shot::timed(3100, 160, 120)];
        let o = |strokes| Outcome {
            strokes,
            holed: true,
        };
        let json = round_json(
            2,
            &[
                HoleResult {
                    par: 2,
                    shots: &hole1,
                    outcome: o(2),
                },
                HoleResult {
                    par: 2,
                    shots: &hole2,
                    outcome: o(1),
                },
            ],
            "Hole in one!",
            "3 strokes - par 4",
            true,
        );
        assert_eq!(
            json,
            r#"{"course_version":2,"par":4,"strokes":3,"holed":true,"holes":[{"par":2,"strokes":2,"holed":true,"shots":[[3072,120,0],[2203,202,0]]},{"par":2,"strokes":1,"holed":true,"shots":[[3100,160,120]]}],"title":"Hole in one!","detail":"3 strokes - par 4","good":true}"#
        );
    }

    #[test]
    fn live_json_has_both_players() {
        let o = |strokes, holed| Outcome { strokes, holed };
        let sam = [o(2, true), o(1, true)];
        let alex = [o(1, true), o(11, false)];
        let json = live_json(2, &[2, 2], 1, &[("Sam", &sam), ("Alex", &alex)]);
        assert_eq!(
            json,
            r#"{"live":true,"course_version":2,"me":1,"pars":[2,2],"players":[{"name":"Sam","strokes":[2,1],"holed":true},{"name":"Alex","strokes":[1,11],"holed":false}]}"#
        );
    }
}
