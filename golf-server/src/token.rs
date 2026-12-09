//! Challenge tokens: a finished round, signed so it can't be forged, packed
//! small enough to live in a URL. Nothing is stored on the server.
//!
//! Layout (then base64url without padding), format 2, a round of a course:
//!
//! ```text
//! format (1) | course version (1) | hole count h (1) |
//!   h x [ shot count n (1) | n x shot (5) ] |
//! nickname length (1) | nickname | tag (16)
//! ```
//!
//! A shot is the angle as u16 little-endian, the power, then the windmill
//! tick as u16 little-endian. The tag is HMAC-SHA256 over everything before
//! it, cut to 16 bytes. Decoding checks the tag, then replays the shots, so a
//! token's score is always what the physics gives for its own course.
//!
//! Format 1, from before courses had more than one hole, is still read: a
//! single hole (course 1 is hole 1 alone) and 3-byte shots:
//!
//! ```text
//! format (1) | hole version (1) | shot count n (1) | n x shot (3) |
//! strokes (1) | nickname length (1) | nickname | tag (16)
//! ```

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use golf_core::{self as golf, Outcome, Shot};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::fmt;

const FORMAT: u8 = 2;
const FORMAT_ONE_HOLE: u8 = 1;
const TAG_LEN: usize = 16;
pub const MIN_KEY_LEN: usize = 32;
pub const MAX_NICKNAME: usize = 16;
/// Most holes a course may have, so tokens stay link-sized.
const MAX_HOLES: usize = 4;
/// Longest possible token: every hole at 10 shots, and a full nickname.
const MAX_TOKEN_CHARS: usize =
    (3 + MAX_HOLES * (1 + 10 * 5) + 1 + MAX_NICKNAME + TAG_LEN) * 4 / 3 + 1;

/// A verified, finished round of a course.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Round {
    pub course_version: u8,
    /// Shots, one list per hole.
    pub holes: Vec<Vec<Shot>>,
    /// Result of each hole.
    pub outcomes: Vec<Outcome>,
    pub nickname: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum RoundError {
    Sim(golf::SimError),
    Nickname,
}

impl fmt::Display for RoundError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RoundError::Sim(e) => write!(f, "{e}"),
            RoundError::Nickname => write!(
                f,
                "nickname must be 1 to {MAX_NICKNAME} letters, digits, spaces or . _ -"
            ),
        }
    }
}

/// Nicknames are short and plain so they fit the game's font and can't break
/// a page or a preview card. Surrounding spaces are trimmed; empty means none.
pub fn clean_nickname(raw: Option<&str>) -> Result<Option<String>, RoundError> {
    let Some(name) = raw.map(str::trim).filter(|n| !n.is_empty()) else {
        return Ok(None);
    };
    let ok = name.len() <= MAX_NICKNAME
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '_' | '-'));
    if ok {
        Ok(Some(name.to_owned()))
    } else {
        Err(RoundError::Nickname)
    }
}

impl Round {
    /// Replay the shots: the only way a score gets into a token.
    pub fn play(
        course_version: u8,
        holes: Vec<Vec<Shot>>,
        nickname: Option<&str>,
    ) -> Result<Self, RoundError> {
        let nickname = clean_nickname(nickname)?;
        let outcomes = golf::simulate_course(course_version, &holes).map_err(RoundError::Sim)?;
        Ok(Self {
            course_version,
            holes,
            outcomes,
            nickname,
        })
    }

    /// Total strokes for the round.
    pub fn strokes(&self) -> u32 {
        self.outcomes.iter().map(|o| o.strokes as u32).sum()
    }

    /// Every hole holed (none ran out of strokes).
    pub fn holed(&self) -> bool {
        self.outcomes.iter().all(|o| o.holed)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TokenError {
    /// Not base64, wrong length, unknown format or bad signature.
    Invalid,
    /// Signed by us but no longer replays to its score, or for a hole this
    /// server doesn't have.
    Stale,
}

pub struct Signer {
    key: Vec<u8>,
}

impl Signer {
    pub fn new(key: &[u8]) -> Result<Self, String> {
        if key.len() < MIN_KEY_LEN {
            return Err(format!("signing key must be at least {MIN_KEY_LEN} bytes"));
        }
        Ok(Self { key: key.to_vec() })
    }

    fn mac(&self, body: &[u8]) -> Hmac<Sha256> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key).expect("HMAC takes any key length");
        mac.update(body);
        mac
    }

    pub fn encode(&self, round: &Round) -> String {
        let nick = round.nickname.as_deref().unwrap_or("").as_bytes();
        let mut body = Vec::with_capacity(64 + nick.len());
        body.extend([FORMAT, round.course_version, round.holes.len() as u8]);
        for shots in &round.holes {
            body.push(shots.len() as u8);
            for s in shots {
                body.extend(s.angle.to_le_bytes());
                body.push(s.power);
                body.extend(s.tick.to_le_bytes());
            }
        }
        body.push(nick.len() as u8);
        body.extend(nick);
        let tag = self.mac(&body).finalize().into_bytes();
        body.extend(&tag[..TAG_LEN]);
        URL_SAFE_NO_PAD.encode(body)
    }

    pub fn decode(&self, token: &str) -> Result<Round, TokenError> {
        if token.len() > MAX_TOKEN_CHARS {
            return Err(TokenError::Invalid);
        }
        let bytes = URL_SAFE_NO_PAD
            .decode(token)
            .map_err(|_| TokenError::Invalid)?;
        let split = bytes
            .len()
            .checked_sub(TAG_LEN)
            .ok_or(TokenError::Invalid)?;
        let (body, tag) = bytes.split_at(split);
        self.mac(body)
            .verify_truncated_left(tag)
            .map_err(|_| TokenError::Invalid)?;

        // Signed by us, so the layout is ours; still parse strictly.
        let mut r = Reader(body);
        let format = r.byte()?;
        let course_version = r.byte()?;
        let mut holes = Vec::new();
        let mut old_strokes = None;
        match format {
            FORMAT => {
                let h = r.byte()? as usize;
                if h > MAX_HOLES {
                    return Err(TokenError::Invalid);
                }
                for _ in 0..h {
                    let n = r.byte()? as usize;
                    let mut shots = Vec::with_capacity(n);
                    for _ in 0..n {
                        let angle = r.u16()?;
                        let power = r.byte()?;
                        shots.push(Shot::timed(angle, power, r.u16()?));
                    }
                    holes.push(shots);
                }
            }
            // One hole, so its hole version is also its course version.
            FORMAT_ONE_HOLE => {
                let n = r.byte()? as usize;
                let mut shots = Vec::with_capacity(n);
                for _ in 0..n {
                    let angle = r.u16()?;
                    shots.push(Shot::new(angle, r.byte()?));
                }
                holes.push(shots);
                old_strokes = Some(r.byte()?);
            }
            _ => return Err(TokenError::Invalid),
        }
        let nick_len = r.byte()? as usize;
        let nick = r.take(nick_len)?;
        if !r.0.is_empty() {
            return Err(TokenError::Invalid);
        }
        let nick = std::str::from_utf8(nick).map_err(|_| TokenError::Invalid)?;
        let nick = (!nick.is_empty()).then_some(nick);

        let round = Round::play(course_version, holes, nick).map_err(|_| TokenError::Stale)?;
        if old_strokes.is_some_and(|s| s as u32 != round.strokes()) {
            return Err(TokenError::Stale);
        }
        Ok(round)
    }
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], TokenError> {
        if self.0.len() < n {
            return Err(TokenError::Invalid);
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, TokenError> {
        Ok(self.take(1)?[0])
    }

    fn u16(&mut self) -> Result<u16, TokenError> {
        Ok(u16::from_le_bytes([self.byte()?, self.byte()?]))
    }
}

/// A random key for tests, made at run time (never written down).
#[cfg(test)]
pub fn test_key() -> Vec<u8> {
    use std::hash::{BuildHasher, Hasher};
    (0..4)
        .flat_map(|i| {
            let mut h = std::collections::hash_map::RandomState::new().build_hasher();
            h.write_u32(i);
            h.finish().to_le_bytes()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ACE: Shot = Shot::new(3219, 230);
    const LAY_UP: Shot = Shot::new(3072, 120);
    const FINISH: Shot = Shot::new(2203, 202);
    /// Hole 2, through the windmill between blades.
    const MILL_ACE: Shot = Shot::timed(3100, 160, 120);

    fn signer() -> Signer {
        Signer::new(&test_key()).unwrap()
    }

    /// Course 2: hole 1 in two, the windmill in one.
    fn three() -> Vec<Vec<Shot>> {
        vec![vec![LAY_UP, FINISH], vec![MILL_ACE]]
    }

    #[test]
    fn round_trips() {
        let s = signer();
        let round = Round::play(2, three(), Some("  Sam  ")).unwrap();
        assert_eq!(round.strokes(), 3);
        assert!(round.holed());
        assert_eq!(round.nickname.as_deref(), Some("Sam"));
        let token = s.encode(&round);
        assert_eq!(s.decode(&token), Ok(round));
    }

    /// Links made before the windmill was added still open.
    #[test]
    fn format_one_tokens_still_decode() {
        let s = signer();
        let mut body = vec![FORMAT_ONE_HOLE, 1, 2];
        for shot in [LAY_UP, FINISH] {
            body.extend(shot.angle.to_le_bytes());
            body.push(shot.power);
        }
        body.extend([2, 3]);
        body.extend(b"Sam");
        let tag = s.mac(&body).finalize().into_bytes();
        body.extend(&tag[..TAG_LEN]);
        let round = s.decode(&URL_SAFE_NO_PAD.encode(&body)).unwrap();
        assert_eq!(round.course_version, 1);
        assert_eq!(round.strokes(), 2);
        assert_eq!(round.nickname.as_deref(), Some("Sam"));
    }

    #[test]
    fn tokens_are_short_and_url_safe() {
        let s = signer();
        let all_out = vec![
            vec![Shot::new(3072, 20); 10],
            vec![Shot::timed(3072, 20, 0); 10],
        ];
        let round = Round::play(2, all_out, Some("Sixteen chars ok")).unwrap();
        assert_eq!(round.strokes(), 22);
        let token = s.encode(&round);
        assert!(token.len() <= MAX_TOKEN_CHARS, "{} chars", token.len());
        assert!(
            token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        let aces = s.encode(&Round::play(2, vec![vec![ACE], vec![MILL_ACE]], None).unwrap());
        assert_eq!(aces.len(), 43);
    }

    #[test]
    fn any_change_breaks_the_signature() {
        let s = signer();
        let token = s.encode(&Round::play(2, three(), None).unwrap());
        let mut bytes = URL_SAFE_NO_PAD.decode(&token).unwrap();
        for i in 0..bytes.len() {
            bytes[i] ^= 1;
            assert_eq!(
                s.decode(&URL_SAFE_NO_PAD.encode(&bytes)),
                Err(TokenError::Invalid),
                "byte {i}"
            );
            bytes[i] ^= 1;
        }
    }

    #[test]
    fn other_keys_are_rejected() {
        let token = signer().encode(&Round::play(2, three(), None).unwrap());
        assert_eq!(signer().decode(&token), Err(TokenError::Invalid));
    }

    #[test]
    fn signed_but_unplayable_is_rejected() {
        // Even with the key, a token can't hold shots that don't finish.
        let s = signer();
        let mut round = Round::play(2, three(), None).unwrap();
        round.holes[1] = vec![Shot::timed(3072, 20, 0)];
        assert_eq!(s.decode(&s.encode(&round)), Err(TokenError::Stale));
    }

    #[test]
    fn junk_is_rejected() {
        let s = signer();
        for junk in [
            "",
            "a",
            "!!!!",
            "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            &"A".repeat(500),
        ] {
            assert_eq!(s.decode(junk), Err(TokenError::Invalid), "{junk:?}");
        }
    }

    #[test]
    fn unfinished_or_bad_rounds_cannot_be_played() {
        assert!(matches!(
            Round::play(2, vec![vec![LAY_UP, FINISH]], None),
            Err(RoundError::Sim(_))
        ));
        assert!(matches!(
            Round::play(2, vec![vec![LAY_UP], vec![MILL_ACE]], None),
            Err(RoundError::Sim(_))
        ));
        assert!(matches!(
            Round::play(9, three(), None),
            Err(RoundError::Sim(_))
        ));
        assert_eq!(
            Round::play(2, three(), Some("<script>")),
            Err(RoundError::Nickname)
        );
        assert_eq!(
            Round::play(2, three(), Some("seventeen chars!!")),
            Err(RoundError::Nickname)
        );
        assert_eq!(Round::play(2, three(), Some("   ")).unwrap().nickname, None);
    }

    #[test]
    fn short_keys_are_refused() {
        assert!(Signer::new(&[7u8; MIN_KEY_LEN - 1]).is_err());
    }
}
