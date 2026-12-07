//! The web page around the game. In the browser, the page shows the result,
//! talks to the server and shares links (see web/index.html); the game only
//! hands it the finished round and waits to be told to play again. Native
//! builds have no page: they show their own result screen.

/// A finished round, as JSON for the page: the shots for the server to
/// replay, plus the score text the game already shows elsewhere.
pub fn round_json(
    hole_version: u8,
    par: u8,
    shots: &[golf_core::Shot],
    outcome: golf_core::Outcome,
    title: &str,
    detail: &str,
    good: bool,
) -> String {
    let shots: Vec<String> = shots
        .iter()
        .map(|s| format!("[{},{}]", s.angle, s.power))
        .collect();
    format!(
        r#"{{"hole_version":{hole_version},"par":{par},"shots":[{}],"strokes":{},"holed":{},"title":"{}","detail":"{}","good":{good}}}"#,
        shots.join(","),
        outcome.strokes,
        outcome.holed,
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
        fn golf_page_hole_version() -> u32;
        fn golf_page_round_over(json: *const u8, len: u32);
        fn golf_page_take_restart() -> u32;
        fn golf_page_sound(kind: u32, strength: f32);
    }

    /// The page shows the result screen.
    pub const HAS_PAGE: bool = true;

    /// The hole a challenge link was made on, if this is one.
    pub fn challenge_hole() -> Option<u8> {
        let v = unsafe { golf_page_hole_version() };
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

    pub fn challenge_hole() -> Option<u8> {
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use golf_core::{Outcome, Shot};

    #[test]
    fn round_json_matches_the_server_request() {
        let json = round_json(
            1,
            2,
            &[Shot::new(3072, 120), Shot::new(2203, 202)],
            Outcome {
                strokes: 2,
                holed: true,
            },
            "Par",
            "2 strokes - par 2",
            true,
        );
        assert_eq!(
            json,
            r#"{"hole_version":1,"par":2,"shots":[[3072,120],[2203,202]],"strokes":2,"holed":true,"title":"Par","detail":"2 strokes - par 2","good":true}"#
        );
    }
}
