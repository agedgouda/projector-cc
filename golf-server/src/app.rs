//! Routes. The server keeps no data: everything about a round is in its token.

use crate::{
    assets::Assets,
    page,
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
}

pub fn router(state: Arc<AppState>) -> Router {
    Router::new()
        .route("/", get(home))
        .route("/c/{token}", get(challenge_page))
        .route("/verify", post(verify))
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

fn page_response(
    state: &AppState,
    card: &page::Card,
    challenge: Option<page::Challenge>,
) -> Response {
    let index = state.assets.text("index.html").unwrap_or_default();
    let html = page::render(index, &state.public_url, card, challenge);
    ([(header::CACHE_CONTROL, "no-cache")], Html(html)).into_response()
}

async fn home(State(state): State<Arc<AppState>>) -> Response {
    page_response(&state, &page::home_card(&state.public_url), None)
}

/// A shared challenge link. A bad or outdated token still gets the game, just
/// without the challenge, so the link is never a dead end.
async fn challenge_page(State(state): State<Arc<AppState>>, Path(token): Path<String>) -> Response {
    match state.signer.decode(&token) {
        Ok(round) => {
            let card = page::challenge_card(&state.public_url, &token, &round);
            let challenge = page::Challenge {
                token: &token,
                hole_version: round.hole_version,
            };
            page_response(&state, &card, Some(challenge))
        }
        Err(_) => {
            let mut res = page_response(&state, &page::home_card(&state.public_url), None);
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
    pub hole_version: u8,
    /// `[angle, power]` pairs, exactly as the client recorded them.
    pub shots: Vec<(u16, u8)>,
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
    pub strokes: u8,
    pub holed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub challenge: Option<ChallengeResult>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct ChallengeResult {
    pub their_strokes: u8,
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
pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        #[derive(Serialize)]
        struct Body {
            error: String,
        }
        (self.0, Json(Body { error: self.1 })).into_response()
    }
}

fn bad_request(msg: impl ToString) -> ApiError {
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
        && c.hole_version != req.hole_version
    {
        return Err(bad_request(format!(
            "this challenge is for hole version {}",
            c.hole_version
        )));
    }

    let shots = req.shots.iter().map(|&(a, p)| Shot::new(a, p)).collect();
    let round =
        Round::play(req.hole_version, shots, req.nickname.as_deref()).map_err(bad_request)?;
    let token = state.signer.encode(&round);

    let challenge = challenger.map(|c| ChallengeResult {
        result: match round.outcome.strokes.cmp(&c.outcome.strokes) {
            Ordering::Less => Verdict::Win,
            Ordering::Greater => Verdict::Lose,
            Ordering::Equal => Verdict::Draw,
        },
        their_strokes: c.outcome.strokes,
        their_holed: c.outcome.holed,
        their_nickname: c.nickname,
    });

    Ok(Json(VerifyResponse {
        url: format!("{}/c/{token}", state.public_url),
        token,
        strokes: round.outcome.strokes,
        holed: round.outcome.holed,
        challenge,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::token::test_key;

    const ACE: (u16, u8) = (3219, 230);
    const LAY_UP: (u16, u8) = (3072, 120);
    const FINISH: (u16, u8) = (2203, 202);
    const INDEX: &[u8] = b"<html><head><title>Minigolf</title></head><body>game</body></html>";

    fn state() -> Arc<AppState> {
        Arc::new(AppState {
            signer: Signer::new(&test_key()).unwrap(),
            assets: Assets::from_files(&[("index.html", INDEX), ("hole.webp", b"img")]),
            public_url: "https://golf.example".to_owned(),
        })
    }

    fn req(shots: &[(u16, u8)], nickname: Option<&str>, challenge: Option<&str>) -> VerifyRequest {
        VerifyRequest {
            hole_version: 1,
            shots: shots.to_vec(),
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
        assert_eq!((res.strokes, res.holed), (2, true));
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
            (2, Some("Sam"))
        );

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
        let mut other_hole = req(&[ACE], None, Some(&two));
        other_hole.hole_version = 2;
        let err = play(&s, other_hole).await.unwrap_err();
        assert_eq!(err.1, "this challenge is for hole version 1");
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
        assert!(html.contains("Sam holed it in 2 strokes. Can you beat that?"));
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
