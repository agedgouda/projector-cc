//! Routes. Nothing about a challenge round is kept: it's all in its token.
//! Live games are held in memory while they're played (see live.rs).

use crate::{
    assets::Assets,
    live, page,
    token::{Round, Signer, TokenError},
};
use axum::{
    Json, Router,
    extract::{DefaultBodyLimit, Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::map_response,
    response::{Html, IntoResponse, Response},
    routing::{get, post},
};
use golf_core::Shot;
use serde::{Deserialize, Serialize};
use std::{cmp::Ordering, sync::Arc};

pub struct AppState {
    pub signer: Signer,
    pub assets: Assets,
    /// e.g. https://example.com/golf, no trailing slash. Used in share links
    /// and preview cards, which need absolute URLs.
    pub public_url: String,
    pub live: live::Rooms,
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/c/{token}", get(challenge_page))
        .route("/g/{id}", get(live_page))
        .route("/verify", post(verify))
        .route("/live", post(live::create))
        .route("/live/{id}/join", post(live::join))
        .route("/live/{id}/shot", post(live::shot))
        .route("/live/{id}/events", get(live::events))
        .route("/healthz", get(|| async { "ok" }))
        .route("/{file}", get(asset))
        .layer(DefaultBodyLimit::max(4 * 1024))
        .layer(map_response(security_headers))
        .with_state(state)
}

/// No cookies, no third parties: the page may only talk to this server.
async fn security_headers(mut res: Response) -> Response {
    let h = res.headers_mut();
    let set = |h: &mut HeaderMap, k, v| {
        h.insert(k, HeaderValue::from_static(v));
    };
    set(
        h,
        header::CONTENT_SECURITY_POLICY,
        "default-src 'self'; script-src 'self' 'unsafe-inline' 'wasm-unsafe-eval'; \
         style-src 'unsafe-inline'; img-src 'self' blob: data:; connect-src 'self'; \
         base-uri 'self'; form-action 'none'; frame-ancestors 'none'",
    );
    set(h, header::X_CONTENT_TYPE_OPTIONS, "nosniff");
    set(h, header::REFERRER_POLICY, "no-referrer");
    res
}

// ---------------------------------------------------------------------------
// Pages and files

fn page_response(state: &AppState, card: &page::Card, extra: page::Extra) -> Response {
    let index = state.assets.text("index.html").unwrap_or_default();
    let html = page::render(index, &state.public_url, card, extra);
    ([(header::CACHE_CONTROL, "no-cache")], Html(html)).into_response()
}

async fn home(State(state): State<Arc<AppState>>) -> Response {
    page_response(
        &state,
        &page::home_card(&state.public_url),
        page::Extra::None,
    )
}

/// A shared challenge link. A bad or outdated token still gets the game, just
/// without the challenge, so the link is never a dead end.
async fn challenge_page(State(state): State<Arc<AppState>>, Path(token): Path<String>) -> Response {
    match state.signer.decode(&token) {
        Ok(round) => {
            let card = page::challenge_card(&state.public_url, &token, &round);
            let challenge = page::Extra::Challenge {
                token: &token,
                course_version: round.course_version,
            };
            page_response(&state, &card, challenge)
        }
        Err(_) => {
            let home = page::home_card(&state.public_url);
            let mut res = page_response(&state, &home, page::Extra::None);
            *res.status_mut() = StatusCode::NOT_FOUND;
            res
        }
    }
}

/// A live game's invite link. Once the game is over or gone, the game's
/// start screen, with a note saying so.
async fn live_page(State(state): State<Arc<AppState>>, Path(id): Path<String>) -> Response {
    match state.live.invite(&id) {
        Some((host, course_version)) => {
            let card = page::live_card(&state.public_url, &id, &host);
            let extra = page::Extra::Live {
                id: &id,
                course_version,
                host: &host,
            };
            page_response(&state, &card, extra)
        }
        None => {
            let home = page::home_card(&state.public_url);
            let note = page::Extra::Note("That game has ended.");
            let mut res = page_response(&state, &home, note);
            *res.status_mut() = StatusCode::NOT_FOUND;
            res
        }
    }
}

async fn asset(
    State(state): State<Arc<AppState>>,
    Path(file): Path<String>,
    headers: HeaderMap,
) -> Response {
    // index.html is only served through the page routes, with its tags.
    if file == "index.html" {
        return StatusCode::NOT_FOUND.into_response();
    }
    state
        .assets
        .serve(&file, &headers)
        .unwrap_or_else(|| StatusCode::NOT_FOUND.into_response())
}

// ---------------------------------------------------------------------------
// Verify

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VerifyRequest {
    pub course_version: u8,
    /// Per hole, `[angle, power, tick]` for each shot, exactly as the client
    /// recorded them.
    pub holes: Vec<Vec<(u16, u8, u16)>>,
    #[serde(default)]
    pub nickname: Option<String>,
    /// The token from the challenge link this round answers, if any.
    #[serde(default)]
    pub challenge: Option<String>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct VerifyResponse {
    pub token: String,
    /// Share link for this round.
    pub url: String,
    /// Total for the round, then each hole's.
    pub strokes: u32,
    pub hole_strokes: Vec<u8>,
    pub holed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub challenge: Option<ChallengeResult>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct ChallengeResult {
    pub their_strokes: u32,
    pub their_hole_strokes: Vec<u8>,
    pub their_holed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub their_nickname: Option<String>,
    /// From the point of view of the player who just played.
    pub result: Verdict,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    Win,
    Lose,
    Draw,
}

#[derive(Debug)]
pub struct ApiError(pub StatusCode, pub String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: String,
        }
        (self.0, Json(Body { error: self.1 })).into_response()
    }
}

pub fn bad_request(msg: impl ToString) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.to_string())
}

/// Replays the shots (the client's own score is never trusted), signs the
/// round, and if it answers a challenge, says who won. Fewer strokes wins;
/// equal is a draw.
pub async fn verify(
    State(state): State<Arc<AppState>>,
    Json(req): Json<VerifyRequest>,
) -> Result<Json<VerifyResponse>, ApiError> {
    let challenger = match req.challenge.as_deref() {
        None => None,
        Some(token) => Some(state.signer.decode(token).map_err(|e| match e {
            TokenError::Invalid => bad_request("challenge link is not valid"),
            TokenError::Stale => bad_request("challenge link is no longer playable"),
        })?),
    };
    if let Some(c) = &challenger
        && c.course_version != req.course_version
    {
        return Err(bad_request(format!(
            "this challenge is for course version {}",
            c.course_version
        )));
    }

    let holes = req
        .holes
        .iter()
        .map(|shots| {
            shots
                .iter()
                .map(|&(a, p, t)| Shot::timed(a, p, t))
                .collect()
        })
        .collect();
    let round =
        Round::play(req.course_version, holes, req.nickname.as_deref()).map_err(bad_request)?;
    let token = state.signer.encode(&round);
    let per_hole = |r: &Round| r.outcomes.iter().map(|o| o.strokes).collect();

    let challenge = challenger.map(|c| ChallengeResult {
        result: match round.strokes().cmp(&c.strokes()) {
            Ordering::Less => Verdict::Win,
            Ordering::Greater => Verdict::Lose,
            Ordering::Equal => Verdict::Draw,
        },
        their_strokes: c.strokes(),
        their_hole_strokes: per_hole(&c),
        their_holed: c.holed(),
        their_nickname: c.nickname,
    });

    Ok(Json(VerifyResponse {
        url: format!("{}/c/{token}", state.public_url),
        token,
        strokes: round.strokes(),
        hole_strokes: per_hole(&round),
        holed: round.holed(),
        challenge,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::test_key;

    type S = (u16, u8, u16);
    const ACE: S = (3219, 230, 0);
    const LAY_UP: S = (3072, 120, 0);
    const FINISH: S = (2203, 202, 0);
    /// Hole 2, through the windmill between blades.
    const MILL: S = (3100, 160, 120);
    const INDEX: &[u8] = b"<html><head><title>Minigolf</title></head><body>game</body></html>";

    fn state() -> Arc<AppState> {
        Arc::new(AppState {
            signer: Signer::new(&test_key()).unwrap(),
            assets: Assets::from_files(&[("index.html", INDEX), ("hole.webp", b"img")]),
            public_url: "https://golf.example".to_owned(),
            live: live::Rooms::default(),
        })
    }

    /// A course-2 round: `hole1` on the dogleg, then the windmill in one.
    fn req(hole1: &[S], nickname: Option<&str>, challenge: Option<&str>) -> VerifyRequest {
        VerifyRequest {
            course_version: 2,
            holes: vec![hole1.to_vec(), vec![MILL]],
            nickname: nickname.map(Into::into),
            challenge: challenge.map(Into::into),
        }
    }

    async fn play(s: &Arc<AppState>, r: VerifyRequest) -> Result<VerifyResponse, ApiError> {
        verify(State(s.clone()), Json(r)).await.map(|j| j.0)
    }

    async fn body(res: Response) -> String {
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
            .await
            .unwrap();
        String::from_utf8(bytes.to_vec()).unwrap()
    }

    #[tokio::test]
    async fn verify_replays_and_signs() {
        let s = state();
        let res = play(&s, req(&[LAY_UP, FINISH], Some("Sam"), None))
            .await
            .unwrap();
        assert_eq!((res.strokes, res.holed), (3, true));
        assert_eq!(res.hole_strokes, vec![2, 1]);
        assert_eq!(res.url, format!("https://golf.example/c/{}", res.token));
        assert!(res.challenge.is_none());
        assert_eq!(
            s.signer.decode(&res.token).unwrap().nickname.as_deref(),
            Some("Sam")
        );
    }

    #[tokio::test]
    async fn unfinished_rounds_are_rejected() {
        let err = play(&state(), req(&[LAY_UP], None, None))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn challenge_win_lose_draw() {
        let s = state();
        let two = play(&s, req(&[LAY_UP, FINISH], Some("Sam"), None))
            .await
            .unwrap()
            .token;

        let win = play(&s, req(&[ACE], None, Some(&two)))
            .await
            .unwrap()
            .challenge
            .unwrap();
        assert_eq!(win.result, Verdict::Win);
        assert_eq!(
            (win.their_strokes, win.their_nickname.as_deref()),
            (3, Some("Sam"))
        );
        assert_eq!(win.their_hole_strokes, vec![2, 1]);

        let draw = play(&s, req(&[LAY_UP, FINISH], None, Some(&two)))
            .await
            .unwrap()
            .challenge
            .unwrap();
        assert_eq!(draw.result, Verdict::Draw);

        let ace = play(&s, req(&[ACE], None, None)).await.unwrap().token;
        let lose = play(&s, req(&[LAY_UP, FINISH], None, Some(&ace)))
            .await
            .unwrap()
            .challenge
            .unwrap();
        assert_eq!(lose.result, Verdict::Lose);
    }

    #[tokio::test]
    async fn bad_challenge_is_rejected() {
        let s = state();
        let err = play(&s, req(&[ACE], None, Some("not-a-token")))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::BAD_REQUEST);

        let two = play(&s, req(&[LAY_UP, FINISH], None, None))
            .await
            .unwrap()
            .token;
        let mut other_course = req(&[ACE], None, Some(&two));
        other_course.course_version = 1;
        other_course.holes.pop();
        let err = play(&s, other_course).await.unwrap_err();
        assert_eq!(err.1, "this challenge is for course version 2");
    }

    #[tokio::test]
    async fn challenge_page_has_preview_card() {
        let s = state();
        let token = play(&s, req(&[LAY_UP, FINISH], Some("Sam"), None))
            .await
            .unwrap()
            .token;
        let res = challenge_page(State(s.clone()), Path(token.clone())).await;
        assert_eq!(res.status(), StatusCode::OK);
        let html = body(res).await;
        assert!(html.contains("Sam went round in 3 strokes. Can you beat that?"));
        assert!(html.contains(&format!("content=\"{token}\"")));
        assert!(html.contains("<body>game</body>"));
    }

    #[tokio::test]
    async fn broken_link_still_gets_the_game() {
        let res = challenge_page(State(state()), Path("garbage".into())).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let html = body(res).await;
        assert!(html.contains("<body>game</body>"));
        assert!(!html.contains("golf-challenge"));
    }

    #[tokio::test]
    async fn assets_and_index() {
        let s = state();
        let res = asset(State(s.clone()), Path("hole.webp".into()), HeaderMap::new()).await;
        assert_eq!(res.status(), StatusCode::OK);
        let res = asset(
            State(s.clone()),
            Path("index.html".into()),
            HeaderMap::new(),
        )
        .await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
        let res = asset(State(s), Path("nope.js".into()), HeaderMap::new()).await;
        assert_eq!(res.status(), StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn security_headers_are_set() {
        let res = security_headers(StatusCode::OK.into_response()).await;
        assert!(
            res.headers()[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("default-src 'self'")
        );
        assert_eq!(res.headers()[header::REFERRER_POLICY], "no-referrer");
        assert!(res.headers().get(header::SET_COOKIE).is_none());
    }
}
