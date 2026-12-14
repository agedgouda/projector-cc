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
}
