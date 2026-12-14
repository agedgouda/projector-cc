//! Live two-player games. One player makes a game and sends the link; the
//! friend who opens it takes the second seat. They take turns a hole at a
//! time: each plays the hole out while the other watches, and who goes first
//! alternates, seat 0 on odd holes and seat 1 on even ones.
//!
//! Games live in memory only, and are dropped once idle (see `sweep`) or
//! when the server restarts. The server replays every shot, so a game's
//! score is always what the physics gives. Clients only ever get shots,
//! which they replay with the same physics to show the other player's ball.
//!
//! Each seat has a random key, kept by its browser, that it sends with each
//! shot and to follow the game. The game's id, in the link, only lets a
//! second player join, once.

use crate::{
    app::{ApiError, AppState, bad_request},
    token::clean_nickname,
};
use axum::{
    Json,
    extract::{Path, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode},
    response::{
        IntoResponse, Response,
        sse::{Event, KeepAlive, Sse},
    },
};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use futures_util::stream;
use golf_core::{self as golf, Course, Shot, SimError};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::{
    collections::{HashMap, VecDeque},
    convert::Infallible,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};
use tokio::sync::watch;

/// Most games held at once, so memory stays bounded.
const MAX_ROOMS: usize = 2000;
/// A game nobody has touched for this long is dropped.
const IDLE_LIMIT: Duration = Duration::from_secs(2 * 60 * 60);
/// A finished game is kept this long, for a reload to show the result.
const DONE_LIMIT: Duration = Duration::from_secs(15 * 60);
/// Event streams send a comment this often, so proxies keep them open.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq, Eq)]
pub enum LiveError {
    /// No such game: never made, or dropped.
    Gone,
    /// Both seats are taken.
    Full,
    /// The key isn't one of this game's.
    BadKey,
    /// The friend hasn't joined yet.
    NotStarted,
    /// Not this seat's turn, or not the shot the game is waiting for.
    OutOfTurn,
    BadShot(SimError),
    /// Too many games at once.
    Busy,
}

impl From<LiveError> for ApiError {
    fn from(e: LiveError) -> Self {
        let (code, msg) = match e {
            LiveError::Gone => (StatusCode::NOT_FOUND, "this game has ended".to_owned()),
            LiveError::Full => (
                StatusCode::CONFLICT,
                "this game already has two players".to_owned(),
            ),
            LiveError::BadKey => (
                StatusCode::FORBIDDEN,
                "not a player in this game".to_owned(),
            ),
            LiveError::NotStarted => (
                StatusCode::CONFLICT,
                "your friend hasn't joined yet".to_owned(),
            ),
            LiveError::OutOfTurn => (StatusCode::CONFLICT, "it's not your turn".to_owned()),
            LiveError::BadShot(e) => (StatusCode::BAD_REQUEST, e.to_string()),
            LiveError::Busy => (
                StatusCode::SERVICE_UNAVAILABLE,
                "too many games right now, try again soon".to_owned(),
            ),
        };
        ApiError(code, msg)
    }
}

fn random_id(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("the system has a random source");
    URL_SAFE_NO_PAD.encode(buf)
}

/// Compares keys without stopping at the first difference.
fn same_key(a: &str, b: &str) -> bool {
    a.len() == b.len()
        && a.bytes()
            .zip(b.bytes())
            .fold(0, |acc, (x, y)| acc | (x ^ y))
            == 0
}

// ---------------------------------------------------------------------------
// A game

pub struct Room {
    course: &'static Course,
    names: [Option<String>; 2],
    keys: [Option<String>; 2],
    /// Each seat's shots, one list per hole.
    shots: [Vec<Vec<Shot>>; 2],
    /// The hole being played, and whether its first or second player is up.
    hole: usize,
    turn: usize,
    /// The ball of the player who is up.
    sim: golf::Sim,
    done: bool,
    /// Every event so far, as JSON; an event's index is its stream id.
    log: Vec<String>,
    /// Open event streams, per seat.
    here: [u32; 2],
    touched: Instant,
    changed: watch::Sender<()>,
}

impl Room {
    /// A new game, with its maker in seat 0. Returns the room and their key.
    pub fn new(course_version: u8, host: &str) -> Result<(Self, String), ApiError> {
        let host = clean_nickname(Some(host))
            .map_err(bad_request)?
            .ok_or_else(|| bad_request("enter your name"))?;
        let course = golf::course(course_version).ok_or_else(|| bad_request("unknown course"))?;
        let key = random_id(24);
        let mut room = Self {
            course,
            names: [None, None],
            keys: [Some(key.clone()), None],
            shots: [
                vec![Vec::new(); course.holes.len()],
                vec![Vec::new(); course.holes.len()],
            ],
            hole: 0,
            turn: 0,
            sim: golf::Sim::new(course.holes[0]),
            done: false,
            log: Vec::new(),
            here: [0, 0],
            touched: Instant::now(),
            changed: watch::channel(()).0,
        };
        room.seat_taken(0, host);
        Ok((room, key))
    }

    fn seat_taken(&mut self, seat: usize, name: String) {
        let n = self.log.len();
        self.log
            .push(json!({"t": "joined", "n": n, "seat": seat, "name": name}).to_string());
        self.names[seat] = Some(name);
        self.touch();
    }

    fn touch(&mut self) {
        self.touched = Instant::now();
        self.changed.send_replace(());
    }

    /// The friend takes the second seat. Returns their key.
    pub fn join(&mut self, name: &str) -> Result<String, ApiError> {
        if self.keys[1].is_some() {
            return Err(LiveError::Full.into());
        }
        let name = clean_nickname(Some(name))
            .map_err(bad_request)?
            .ok_or_else(|| bad_request("enter your name"))?;
        let key = random_id(24);
        self.keys[1] = Some(key.clone());
        self.seat_taken(1, name);
        Ok(key)
    }

    pub fn seat(&self, key: &str) -> Result<usize, LiveError> {
        (0..2)
            .find(|&s| self.keys[s].as_deref().is_some_and(|k| same_key(k, key)))
            .ok_or(LiveError::BadKey)
    }

    pub fn host(&self) -> &str {
        self.names[0].as_deref().unwrap_or("")
    }

    pub fn course_version(&self) -> u8 {
        self.course.version
    }

    /// The seat that is up: seat 0 starts the first hole, seat 1 the
    /// second, and so on.
    pub fn player(&self) -> usize {
        (self.hole + self.turn) % 2
    }

    /// Play `seat`'s next shot. `hole` and `index` say which shot the client
    /// means, so a resent shot is accepted once and then ignored.
    pub fn shoot(
        &mut self,
        seat: usize,
        hole: usize,
        index: usize,
        shot: Shot,
    ) -> Result<(), LiveError> {
        if self.keys[1].is_none() {
            return Err(LiveError::NotStarted);
        }
        if self.shots[seat].get(hole).and_then(|s| s.get(index)) == Some(&shot) {
            return Ok(()); // already played
        }
        if self.done
            || seat != self.player()
            || hole != self.hole
            || index != self.shots[seat][hole].len()
        {
            return Err(LiveError::OutOfTurn);
        }
        self.sim.shoot(shot).map_err(LiveError::BadShot)?;
        self.sim.run_until_rest();
        self.shots[seat][hole].push(shot);
        let n = self.log.len();
        self.log.push(
            json!({
                "t": "shot", "n": n, "seat": seat, "hole": hole,
                "shot": [shot.angle, shot.power, shot.tick],
            })
            .to_string(),
        );
        if self.sim.outcome().is_some() {
            self.turn += 1;
            if self.turn == 2 {
                self.turn = 0;
                self.hole += 1;
            }
            if self.hole == self.course.holes.len() {
                self.done = true;
            } else {
                self.sim = golf::Sim::new(self.course.holes[self.hole]);
            }
        }
        self.touch();
        Ok(())
    }

    fn expired(&self, now: Instant) -> bool {
        let limit = if self.done { DONE_LIMIT } else { IDLE_LIMIT };
        now.duration_since(self.touched) > limit
    }
}

// ---------------------------------------------------------------------------
// All games

#[derive(Default)]
pub struct Rooms {
    rooms: Mutex<HashMap<String, Room>>,
}

impl Rooms {
    pub fn lock(&self) -> MutexGuard<'_, HashMap<String, Room>> {
        // A panic elsewhere can't leave a room half-changed: every change
        // is checked before it is made.
        self.rooms.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hold a new game. Returns its id.
    pub fn add(&self, room: Room) -> Result<String, LiveError> {
        let mut rooms = self.lock();
        if rooms.len() >= MAX_ROOMS {
            return Err(LiveError::Busy);
        }
        let id = random_id(12);
        rooms.insert(id.clone(), room);
        Ok(id)
    }

    /// Drop idle and long-finished games. Their event streams then end.
    pub fn sweep(&self) {
        self.sweep_at(Instant::now());
    }

    fn sweep_at(&self, now: Instant) {
        self.lock().retain(|_, r| !r.expired(now));
    }

    /// Who made a game, and its course, for its page.
    pub fn invite(&self, id: &str) -> Option<(String, u8)> {
        self.lock()
            .get(id)
            .map(|r| (r.host().to_owned(), r.course_version()))
    }
}

// ---------------------------------------------------------------------------
// Routes

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NameRequest {
    pub name: String,
}

#[derive(Debug, Serialize)]
pub struct SeatResponse {
    pub id: String,
    pub seat: usize,
    pub key: String,
    /// The game's link, for the friend.
    pub url: String,
    pub course_version: u8,
}

/// Make a game. The maker takes seat 0.
pub async fn create(
    State(state): State<Arc<AppState>>,
    Json(req): Json<NameRequest>,
) -> Result<Json<SeatResponse>, ApiError> {
    let (room, key) = Room::new(golf::LATEST_COURSE, &req.name)?;
    let course_version = room.course_version();
    let id = state.live.add(room)?;
    Ok(Json(SeatResponse {
        url: format!("{}/g/{id}", state.public_url),
        id,
        seat: 0,
        key,
        course_version,
    }))
}

/// Take the second seat.
pub async fn join(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<NameRequest>,
) -> Result<Json<SeatResponse>, ApiError> {
    let mut rooms = state.live.lock();
    let room = rooms.get_mut(&id).ok_or(LiveError::Gone)?;
    let key = room.join(&req.name)?;
    Ok(Json(SeatResponse {
        url: format!("{}/g/{id}", state.public_url),
        seat: 1,
        key,
        course_version: room.course_version(),
        id,
    }))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ShotRequest {
    pub key: String,
    pub hole: usize,
    /// The shot's place in this seat's shots on the hole, from 0.
    pub index: usize,
    /// `[angle, power, tick]`, as for /verify.
    pub shot: (u16, u8, u16),
}

pub async fn shot(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(req): Json<ShotRequest>,
) -> Result<StatusCode, ApiError> {
    let mut rooms = state.live.lock();
    let room = rooms.get_mut(&id).ok_or(LiveError::Gone)?;
    let seat = room.seat(&req.key)?;
    let (a, p, t) = req.shot;
    room.shoot(seat, req.hole, req.index, Shot::timed(a, p, t))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Debug, Deserialize)]
pub struct EventsQuery {
    pub key: String,
}

/// Counts a seat's open stream for as long as the stream lives.
struct Presence {
    state: Arc<AppState>,
    id: String,
    seat: usize,
}

impl Drop for Presence {
    fn drop(&mut self) {
        if let Some(room) = self.state.live.lock().get_mut(&self.id) {
            room.here[self.seat] = room.here[self.seat].saturating_sub(1);
            room.changed.send_replace(());
        }
    }
}

struct Follow {
    presence: Presence,
    /// Index of the next logged event to send.
    next: usize,
    synced: bool,
    here: Option<[bool; 2]>,
    changed: watch::Receiver<()>,
    queue: VecDeque<Event>,
    ended: bool,
}

/// The game as it happens, as server-sent events: everything logged so far
/// (or since `Last-Event-ID`), then `sync`, then each event as it comes.
/// `presence` says which seats have the game open; it isn't logged.
pub async fn events(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(q): Query<EventsQuery>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let after = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<usize>().ok())
        .map_or(0, |n| n + 1);
    let (seat, changed) = {
        let mut rooms = state.live.lock();
        let room = rooms.get_mut(&id).ok_or(LiveError::Gone)?;
        let seat = room.seat(&q.key)?;
        room.here[seat] += 1;
        room.touch();
        (seat, room.changed.subscribe())
    };
    let follow = Follow {
        presence: Presence { state, id, seat },
        next: after,
        synced: false,
        here: None,
        changed,
        queue: VecDeque::new(),
        ended: false,
    };
    let sse = Sse::new(stream::unfold(follow, next_event))
        .keep_alive(KeepAlive::new().interval(KEEP_ALIVE));
    let mut res = sse.into_response();
    // Tell nginx not to hold events back in its buffer.
    res.headers_mut()
        .insert("x-accel-buffering", HeaderValue::from_static("no"));
    Ok(res)
}

async fn next_event(mut f: Follow) -> Option<(Result<Event, Infallible>, Follow)> {
    loop {
        if let Some(ev) = f.queue.pop_front() {
            return Some((Ok(ev), f));
        }
        if f.ended {
            return None;
        }
        {
            let rooms = f.presence.state.live.lock();
            match rooms.get(&f.presence.id) {
                None => {
                    f.queue.push_back(Event::default().data(r#"{"t":"gone"}"#));
                    f.ended = true;
                }
                Some(room) => {
                    for (i, data) in room.log.iter().enumerate().skip(f.next) {
                        f.queue
                            .push_back(Event::default().id(i.to_string()).data(data.as_str()));
                    }
                    f.next = f.next.max(room.log.len());
                    if !f.synced {
                        f.synced = true;
                        f.queue.push_back(Event::default().data(r#"{"t":"sync"}"#));
                    }
                    let here = room.here.map(|n| n > 0);
                    if f.here != Some(here) {
                        f.here = Some(here);
                        f.queue.push_back(
                            Event::default()
                                .data(json!({"t": "presence", "here": here}).to_string()),
                        );
                    }
                }
            }
        }
        if f.queue.is_empty() && f.changed.changed().await.is_err() {
            // The room was dropped.
            f.queue.push_back(Event::default().data(r#"{"t":"gone"}"#));
            f.ended = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type S = Shot;
    const ACE: S = Shot::new(3219, 230);
    const LAY_UP: S = Shot::new(3072, 120);
    const FINISH: S = Shot::new(2203, 202);
    /// Course 2, hole 2: through the windmill between blades.
    const MILL: S = Shot::timed(3100, 160, 120);

    fn room() -> (Room, String, String) {
        let (mut room, host) = Room::new(2, "Sam").unwrap();
        let friend = room.join(" Alex ").unwrap();
        (room, host, friend)
    }

    #[test]
    fn players_take_turns_by_hole_and_alternate_who_starts() {
        let (mut r, host, friend) = room();
        assert_eq!((r.seat(&host), r.seat(&friend)), (Ok(0), Ok(1)));
        assert_eq!(r.names[1].as_deref(), Some("Alex"));

        // Hole 1: Sam first, in two; then Alex, in one.
        assert_eq!(r.player(), 0);
        assert_eq!(r.shoot(1, 0, 0, ACE), Err(LiveError::OutOfTurn));
        r.shoot(0, 0, 0, LAY_UP).unwrap();
        assert_eq!(r.player(), 0);
        r.shoot(0, 0, 1, FINISH).unwrap();
        assert_eq!(r.player(), 1);
        r.shoot(1, 0, 0, ACE).unwrap();

        // Hole 2: Alex goes first this time.
        assert_eq!((r.hole, r.player()), (1, 1));
        assert_eq!(r.shoot(0, 1, 0, MILL), Err(LiveError::OutOfTurn));
        r.shoot(1, 1, 0, MILL).unwrap();
        assert!(!r.done);
        r.shoot(0, 1, 0, MILL).unwrap();
        assert!(r.done);
        assert_eq!(r.shoot(0, 1, 1, MILL), Err(LiveError::OutOfTurn));

        // Joins, then every shot, in order.
        assert_eq!(r.log.len(), 2 + 5);
        assert_eq!(
            r.log[2],
            r#"{"hole":0,"n":2,"seat":0,"shot":[3072,120,0],"t":"shot"}"#
        );
    }

    #[test]
    fn a_resent_shot_counts_once() {
        let (mut r, _, _) = room();
        r.shoot(0, 0, 0, LAY_UP).unwrap();
        r.shoot(0, 0, 0, LAY_UP).unwrap();
        assert_eq!(r.shots[0][0], vec![LAY_UP]);
        assert_eq!(r.shoot(0, 0, 0, ACE), Err(LiveError::OutOfTurn));
    }

    #[test]
    fn no_play_before_the_friend_joins() {
        let (mut r, _) = Room::new(2, "Sam").unwrap();
        assert_eq!(r.shoot(0, 0, 0, ACE), Err(LiveError::NotStarted));
    }

    #[test]
    fn two_seats_only() {
        let (mut r, _, _) = room();
        assert!(r.join("Third").is_err());
        assert_eq!(r.seat("guess"), Err(LiveError::BadKey));
    }

    #[test]
    fn names_are_required_and_checked() {
        assert!(Room::new(2, "  ").is_err());
        assert!(Room::new(2, "<b>").is_err());
        let (mut r, _) = Room::new(2, "Sam").unwrap();
        assert!(r.join("").is_err());
        assert!(r.keys[1].is_none());
    }

    #[test]
    fn bad_shots_are_refused() {
        let (mut r, _, _) = room();
        // Hole 1 has no windmill, so its shots can't be timed.
        assert_eq!(
            r.shoot(0, 0, 0, Shot::timed(3072, 120, 5)),
            Err(LiveError::BadShot(SimError::InvalidShot))
        );
        assert!(r.shots[0][0].is_empty());
    }

    fn app() -> Arc<AppState> {
        use crate::{
            assets::Assets,
            token::{Signer, test_key},
        };
        Arc::new(AppState {
            signer: Signer::new(&test_key()).unwrap(),
            assets: Assets::from_files(&[("index.html", b"<html><head></head></html>")]),
            public_url: "https://golf.example".to_owned(),
            live: Rooms::default(),
        })
    }

    /// The stream's text up to and including the next frame with `want`.
    async fn read_until(
        body: &mut (impl futures_util::Stream<Item = Result<axum::body::Bytes, axum::Error>> + Unpin),
        want: &str,
    ) -> String {
        use futures_util::StreamExt;
        let mut text = String::new();
        while !text.contains(want) {
            let chunk = tokio::time::timeout(Duration::from_secs(2), body.next())
                .await
                .expect("an event in time")
                .expect("stream still open")
                .unwrap();
            text.push_str(std::str::from_utf8(&chunk).unwrap());
        }
        text
    }

    #[tokio::test]
    async fn the_stream_replays_the_game_then_follows_it() {
        let s = app();
        let name = |n: &str| Json(NameRequest { name: n.into() });
        let host = create(State(s.clone()), name("Sam")).await.unwrap().0;
        assert_eq!(host.url, format!("https://golf.example/g/{}", host.id));
        let id = || Path(host.id.clone());
        let friend = join(State(s.clone()), id(), name("Alex")).await.unwrap().0;
        assert_eq!(friend.seat, 1);
        let err = join(State(s.clone()), id(), name("Third"))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);

        let shoot = |key: &str, index, shot: (u16, u8, u16)| {
            Json(ShotRequest {
                key: key.to_owned(),
                hole: 0,
                index,
                shot,
            })
        };
        shot(State(s.clone()), id(), shoot(&host.key, 0, (3072, 120, 0)))
            .await
            .unwrap();
        let err = shot(
            State(s.clone()),
            id(),
            shoot(&friend.key, 0, (3219, 230, 0)),
        )
        .await
        .unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        let err = shot(State(s.clone()), id(), shoot("nope", 1, (3072, 120, 0)))
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::FORBIDDEN);

        let q = Query(EventsQuery {
            key: friend.key.clone(),
        });
        let res = events(State(s.clone()), id(), q, HeaderMap::new())
            .await
            .unwrap();
        assert_eq!(res.headers()["x-accel-buffering"], "no");
        let mut body = res.into_body().into_data_stream();
        let backlog = read_until(&mut body, "presence").await;
        let order = [
            "\"name\":\"Sam\"",
            "\"name\":\"Alex\"",
            "[3072,120,0]",
            "sync",
            "presence",
        ];
        let at: Vec<usize> = order.iter().map(|w| backlog.find(w).unwrap()).collect();
        assert!(at.windows(2).all(|w| w[0] < w[1]), "{backlog}");
        assert!(backlog.contains("id: 2\n"), "{backlog}");

        // A shot played now comes straight through.
        shot(State(s.clone()), id(), shoot(&host.key, 1, (2203, 202, 0)))
            .await
            .unwrap();
        let next = read_until(&mut body, "[2203,202,0]").await;
        assert!(next.contains("id: 3\n"), "{next}");

        // A reconnect gets only what it missed.
        let mut h = HeaderMap::new();
        h.insert("last-event-id", HeaderValue::from_static("2"));
        let q = Query(EventsQuery {
            key: host.key.clone(),
        });
        let res = events(State(s.clone()), id(), q, h).await.unwrap();
        let mut body2 = res.into_body().into_data_stream();
        let missed = read_until(&mut body2, "sync").await;
        assert!(
            missed.contains("[2203,202,0]") && !missed.contains("Sam"),
            "{missed}"
        );

        // Once the game is dropped, its streams say so and end.
        s.live.lock().clear();
        read_until(&mut body, "gone").await;
        let q = Query(EventsQuery {
            key: host.key.clone(),
        });
        let err = events(State(s), id(), q, HeaderMap::new())
            .await
            .unwrap_err();
        assert_eq!(err.0, StatusCode::NOT_FOUND);
    }

    #[test]
    fn idle_games_are_dropped() {
        let rooms = Rooms::default();
        let (room, _) = Room::new(2, "Sam").unwrap();
        let id = rooms.add(room).unwrap();
        assert_eq!(rooms.invite(&id), Some(("Sam".to_owned(), 2)));
        let later = Instant::now() + IDLE_LIMIT;
        rooms.sweep_at(later - DONE_LIMIT);
        assert!(rooms.invite(&id).is_some());
        rooms.sweep_at(later + Duration::from_secs(1));
        assert_eq!(rooms.invite(&id), None);
    }
}
