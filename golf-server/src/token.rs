//! Challenge tokens: a finished round, signed so it can't be forged, packed
//! small enough to live in a URL. Nothing is stored on the server.
//!
//! Layout (then base64url without padding):
//!
//! ```text
//! format (1) | hole version (1) | shot count n (1) | n x shot (3) |
//! strokes (1) | nickname length (1) | nickname | tag (16)
//! ```
//!
//! A shot is the angle as u16 little-endian, then the power. The tag is
//! HMAC-SHA256 over everything before it, cut to 16 bytes. Decoding checks
//! the tag, then replays the shots: a token is only accepted if its score is
//! what the physics gives for its own hole version.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use golf_core::{self as golf, Outcome, Shot};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::fmt;

const FORMAT: u8 = 1;
const TAG_LEN: usize = 16;
pub const MIN_KEY_LEN: usize = 32;
pub const MAX_NICKNAME: usize = 16;
/// Longest possible token: 10 shots and a full nickname.
const MAX_TOKEN_CHARS: usize = 96;

/// A verified, finished round.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Round {
    pub hole_version: u8,
    pub shots: Vec<Shot>,
    pub outcome: Outcome,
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
        hole_version: u8,
        shots: Vec<Shot>,
        nickname: Option<&str>,
    ) -> Result<Self, RoundError> {
        let nickname = clean_nickname(nickname)?;
        let outcome = golf::simulate(hole_version, &shots).map_err(RoundError::Sim)?;
        Ok(Self {
            hole_version,
            shots,
            outcome,
            nickname,
        })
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
        let mut body = Vec::with_capacity(5 + round.shots.len() * 3 + nick.len() + TAG_LEN);
        body.extend([FORMAT, round.hole_version, round.shots.len() as u8]);
        for s in &round.shots {
            body.extend(s.angle.to_le_bytes());
            body.push(s.power);
        }
        body.push(round.outcome.strokes);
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
        if r.byte()? != FORMAT {
            return Err(TokenError::Invalid);
        }
        let hole_version = r.byte()?;
        let n = r.byte()? as usize;
        let mut shots = Vec::with_capacity(n);
        for _ in 0..n {
            let angle = u16::from_le_bytes([r.byte()?, r.byte()?]);
            shots.push(Shot::new(angle, r.byte()?));
        }
        let strokes = r.byte()?;
        let nick_len = r.byte()? as usize;
        let nick = r.take(nick_len)?;
        if !r.0.is_empty() {
            return Err(TokenError::Invalid);
        }
        let nick = std::str::from_utf8(nick).map_err(|_| TokenError::Invalid)?;
        let nick = (!nick.is_empty()).then_some(nick);

        let round = Round::play(hole_version, shots, nick).map_err(|_| TokenError::Stale)?;
        if round.outcome.strokes != strokes {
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

    fn signer() -> Signer {
        Signer::new(&test_key()).unwrap()
    }

    #[test]
    fn round_trips() {
        let s = signer();
        let round = Round::play(1, vec![LAY_UP, FINISH], Some("  Sam  ")).unwrap();
        assert_eq!(
            round.outcome,
            Outcome {
                strokes: 2,
                holed: true
            }
        );
        assert_eq!(round.nickname.as_deref(), Some("Sam"));
        let token = s.encode(&round);
        assert_eq!(s.decode(&token), Ok(round));
    }

    #[test]
    fn tokens_are_short_and_url_safe() {
        let s = signer();
        let round =
            Round::play(1, vec![Shot::new(3072, 20); 10], Some("Sixteen chars ok")).unwrap();
        let token = s.encode(&round);
        assert!(token.len() <= MAX_TOKEN_CHARS, "{} chars", token.len());
        assert!(
            token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        );
        let ace = s.encode(&Round::play(1, vec![ACE], None).unwrap());
        assert_eq!(ace.len(), 32);
    }

    #[test]
    fn any_change_breaks_the_signature() {
        let s = signer();
        let token = s.encode(&Round::play(1, vec![LAY_UP, FINISH], None).unwrap());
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
        let token = signer().encode(&Round::play(1, vec![ACE], None).unwrap());
        assert_eq!(signer().decode(&token), Err(TokenError::Invalid));
    }

    #[test]
    fn signed_but_wrong_score_is_rejected() {
        // Even with the key, a token can't claim a score the shots don't give.
        let s = signer();
        let mut round = Round::play(1, vec![LAY_UP, FINISH], None).unwrap();
        round.outcome.strokes = 1;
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
            Round::play(1, vec![LAY_UP], None),
            Err(RoundError::Sim(_))
        ));
        assert!(matches!(
            Round::play(9, vec![ACE], None),
            Err(RoundError::Sim(_))
        ));
        assert_eq!(
            Round::play(1, vec![ACE], Some("<script>")),
            Err(RoundError::Nickname)
        );
        assert_eq!(
            Round::play(1, vec![ACE], Some("seventeen chars!!")),
            Err(RoundError::Nickname)
        );
        assert_eq!(
            Round::play(1, vec![ACE], Some("   ")).unwrap().nickname,
            None
        );
    }

    #[test]
    fn short_keys_are_refused() {
        assert!(Signer::new(&[7u8; MIN_KEY_LEN - 1]).is_err());
    }
}
