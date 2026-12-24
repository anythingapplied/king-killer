//! King Killer game server: HTTP + WebSocket transport, SQLite persistence.
//!
//! # Rooms vs games
//!
//! A [`Room`] outlives any single deal. Members hold a `seat` and keep it
//! across re-deals, so `NewGame` can change the player count without anyone
//! losing their identity. Seats below the current player count are players;
//! seats at or above it are spectators.
//!
//! # Authority
//!
//! A connection is identified by the browser's `HttpOnly` profile cookie: the
//! server finds the member that profile holds in the room and *derives* the
//! seat from that member's token, which never leaves the server
//! (`member_token_for`). A seat number is public, so nothing a client asserts
//! about which seat it holds is trusted.
//! That identity gates host-only actions (`NewGame`/`Reset`), acting as
//! yourself (`SetName`, `SendChat`) and taking your own turn, and it decides
//! how much of the state a connection is shown (see `redact_for`).
//!
//! Rejected actions are dropped *before* being timestamped, persisted, or
//! broadcast, and the client is not told. That is deliberate — the UI hides
//! or disables what you may not do — but it means a client/server rule
//! divergence looks like an unresponsive button, not an error.
//!
//! # Lifecycle
//!
//! The whole [`Room`] is serialized into `state_json` on every action, so new
//! room-level fields need `#[serde(default)]` but no migration. The process
//! exits after [`idle_timeout`] with no activity (scale-to-zero); clients
//! reconnect transparently and replay any buffered actions, so a shutdown
//! mid-game is invisible. Chat and game state therefore have to survive in the
//! database, not in memory.
//!
//! # Changes
//!
//! * 2026-11-25: A join now broadcasts the room. It only saved it, so players
//!   already connected kept showing "P2", "P3"... for everyone who joined
//!   after them until the next move. `broadcast_room` is now the one place a
//!   room is sent to its connections.
//! * 2026-11-27: Leaderboard. Create and join link the member to a lasting
//!   player profile (an HttpOnly cookie; see `profiles`), a finished game is
//!   recorded, and `GET /api/leaderboard` serves the standings. CORS is gone
//!   (the page and API share one origin), and every POST must carry
//!   `X-Requested-With: king-killer` so other sites can't use the cookie.
//! * 2026-11-27: Standards fixes. A failed save or history write is logged
//!   (they were discarded silently). Every response, the page included,
//!   carries a Content-Security-Policy, HSTS, nosniff and Referrer-Policy;
//!   `GET /api/health` checks the database and reports the commit; creating
//!   and joining rooms are rate-limited per client (`limits`); and WebSocket
//!   messages are capped at 16 KiB (the default was 64 MiB).
//! * 2026-11-28: Data older than 3 years is removed at startup and daily
//!   (`retention`). Anonymous play is a recorded, approved deviation from
//!   Standards 4.2 - see the README's "Approved deviations".
//! * 2026-11-29: Seat tokens no longer reach the page. They were returned by
//!   create/join and kept in `localStorage`, readable by any script there
//!   (Standards 4.2). The socket, `GET /api/game/{id}`, join and push now find
//!   the member from the profile cookie (`member_token_for`); joining again
//!   returns the seat already held. A token an older page saved is accepted
//!   once and linked to the cookie.
//! * 2026-11-29: Device linking. `POST /api/profile/link-code` issues a
//!   one-time code; `POST /api/profile/link` puts another browser on that
//!   profile (its own cookie, its seats moved over). Entering codes is
//!   rate-limited. The light, optional sign-in the approved 4.2 deviation
//!   allows - no passwords.
//! * 2026-12-02: A new deal shuffles the seats (who plays is unchanged:
//!   host, connected, newest) and draws the starter from a bag - a random
//!   seated player who hasn't started this round, refilled once everyone has,
//!   never the person who just went. Replaces the fixed order and strict
//!   rotation, which made every game look alike. Both draws come from the
//!   deal's seed (`SEATING_SALT`); `Room::started` holds the bag.
//! * 2026-12-05: `GET /api/profile/stats` returns the caller's own record
//!   (see `profiles::player_stats`).
//! * 2026-12-07: Snapshots no longer carry the deal's seed or RNG state, which
//!   let a client rebuild the deck order and every hidden hand. `seed` is now
//!   a one-way fingerprint of it (`deal_fingerprint`) and `rng` is blank.
//! * 2026-12-07: Replays. Each deal records its starting state (`record_deal`),
//!   and `GET /api/game/{id}/replay/{seed}` rebuilds a finished deal move by
//!   move (`replay`). A finished game's snapshot carries `replay_seed`.
//! * 2026-12-07: Daily challenge (`daily`): create with `daily: true` for
//!   today's deal, scored at the finish; `GET /api/daily` serves the boards.
//!   Today's challenge never gives away its seed or replay.
//! * 2026-12-04: `backfill-results [--apply]` on the command line credits
//!   games that finished before the leaderboard to profiles, then exits
//!   (`backfill`). `--alias OLD=NEW` credits one name as another.
//! * 2026-12-05: `delete-room <ID> [--apply]` removes one room (`admin`).
//! * 2026-12-07: Live deals take their seed from the OS's secure random
//!   source (`fresh_game`), not the clock, so a seed can't be guessed from
//!   when a game started.
//! * 2026-12-08: A daily deal is dealt under the rules version it was first
//!   drawn under (`daily::DailyDeal`).
//! * 2026-12-14: `run_migrations` ignores migrations the database has that
//!   this build doesn't, so an older image can be rolled back to; a daily
//!   deal this build can't deal answers with an error; `test_support` for
//!   tests. Review of #38.
//! * 2026-12-23: Game reviews (`review`): `GET /api/game/{id}/review/{seed}`
//!   answers with a finished game's best and worst move, made in the
//!   background the first time it is asked for.

mod admin;
mod backfill;
mod daily;
mod lab;
mod limits;
mod profiles;
mod push;
mod replay;
mod retention;
mod review;
#[cfg(test)]
mod test_support;

use axum::{
    extract::Query,
    extract::{Path, State, WebSocketUpgrade, ws::{Message, WebSocket}},
    response::IntoResponse,
    routing::{get, post},
    Json, Router,
};
use tower_http::services::{ServeDir, ServeFile};
use king_killer_core::{Card, GameRng, GameState, GameStatus, Rank};
use serde::{Deserialize, Serialize};
use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::sync::{broadcast, mpsc};
use futures::{SinkExt, StreamExt};
use axum_extra::extract::cookie::CookieJar;
use rand::seq::IndexedRandom;
use rand::RngExt;

#[derive(Clone)]
struct AppState {
    rooms: Arc<RwLock<HashMap<String, Room>>>,
    broadcasts: Arc<RwLock<HashMap<String, broadcast::Sender<ServerMessage>>>>,
    last_activity: Arc<RwLock<Instant>>,
    db: SqlitePool,
    /// Web Push sender; `None` when VAPID keys aren't configured, in which
    /// case push is simply off. See `push.rs`.
    push: Option<Arc<push::Vapid>>,
    /// Rate limits on the endpoints that need no seat. See `limits.rs`.
    limits: Arc<limits::Limits>,
    /// Reviews of finished games being made now. See `review.rs`.
    reviews: Arc<review::Reviews>,
}

/// A person attached to a room. Seats below the current game's player count
/// are that game's players; seats at or above it are spectators ("watching").
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct Member {
    seat: usize,
    name: String,
    /// True for whoever first joined this room. The host is the only member
    /// allowed to start a new deal (`NewGame`/`Reset`) — a spectator, or any
    /// later-joining player, could otherwise reset the table out from under
    /// everyone mid-game. `#[serde(default)]` keeps a room persisted before
    /// this field existed loadable, as `false`, i.e. no host.
    #[serde(default)]
    host: bool,
    /// Secret proving a connection owns this seat. Issued once by `join` (or
    /// `create`), stored by that client, and presented on the WebSocket.
    ///
    /// This is the only thing that makes a seat *yours*: a seat number is
    /// public, so before tokens a client could simply claim to be somebody
    /// else. Never leaves the server except in the one response that issues it
    /// — in particular `RoomSnapshot` carries [`MemberView`], not this.
    ///
    /// `#[serde(default)]` loads rooms persisted before tokens existed; an
    /// empty token matches nothing, so those members cannot be authenticated.
    /// Their player seats are reclaimed by the next joiner instead - see
    /// [`legacy_member_to_reclaim`].
    #[serde(default)]
    token: String,
    /// Monotonic per room, in the order members arrived. Used to pick who
    /// plays when a new deal has fewer seats than the room has people: the
    /// host, then the most recent arrivals. Seats can't stand in for this,
    /// since a re-deal reassigns them.
    #[serde(default)]
    joined_seq: u64,
}

/// The public face of a member: everything except the seat's secret.
///
/// Deliberately a separate type rather than `#[serde(skip)]` on the token —
/// the whole `Room` is serialized to `state_json` for persistence, so skipping
/// the field would silently stop saving it. This way the compiler enforces
/// that what goes to clients cannot carry it.
#[derive(Debug, Clone, Serialize, PartialEq)]
struct MemberView {
    seat: usize,
    name: String,
    host: bool,
}

impl From<&Member> for MemberView {
    fn from(m: &Member) -> Self {
        MemberView { seat: m.seat, name: m.name.clone(), host: m.host }
    }
}

/// A seat secret. 32 chars from the same alphabet as room codes.
fn new_token() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut rng = rand::rng();
    (0..32).map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char).collect()
}

/// The seat a connection is entitled to act as, proven by its token.
///
/// An absent, empty or unrecognised token is nobody: such a connection may
/// watch, but `should_apply` will refuse every action it sends.
fn seat_for_token(room: &Room, token: Option<&str>) -> Option<usize> {
    let token = token?;
    if token.is_empty() {
        return None;
    }
    room.members.iter().find(|m| m.token == token).map(|m| m.seat)
}

/// Room chat is capped: the whole room is serialized into `state_json` on
/// every action and pushed to every client in each snapshot, so an unbounded
/// backlog would grow both the DB row and every broadcast for the session.
const CHAT_CAP: usize = 100;
/// Per-message ceiling, applied in `chars` so a multi-byte message can never be
/// cut mid-codepoint (slicing bytes would panic).
const CHAT_MAX_LEN: usize = 300;

#[derive(Serialize, Deserialize, Clone, Debug)]
struct ChatMessage {
    /// Seat of the sender, taken from the socket's authenticated seat - never
    /// from the message body.
    seat: usize,
    /// The sender's current name. Stamped at send time and rewritten by
    /// `SetName`, so a rename is reflected across the whole log.
    name: String,
    text: String,
    /// Unix epoch millis. Clients format it; the server just stamps it.
    at: u64,
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// A room is a persistent set of members plus the currently running game.
/// A room outlives any single deal: once a game finishes (or even mid-game), a
/// new deal with a different number of players can be started in the same room.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Room {
    id: String,
    members: Vec<Member>,
    game: GameState,
    /// Room-level, not game-level: chat survives a new deal. `#[serde(default)]`
    /// keeps rooms persisted before chat existed loadable.
    #[serde(default)]
    chat: Vec<ChatMessage>,
    /// Open WebSocket connections per member token, so a re-deal can tell who
    /// is actually here. Members are never removed, and a join without a saved
    /// token (another device, a private window, cleared storage) mints a new
    /// one - so the roster fills with seats nobody is sitting in.
    ///
    /// In memory only: after a restart nobody is connected until clients
    /// reconnect, which they do on their own.
    #[serde(skip)]
    live: HashMap<String, usize>,
    /// The seat that went first in the current game. The next deal adds that
    /// person to `started` before seats move. `current_player_index` can't
    /// stand in for this - by the time the host deals again it's whoever's
    /// turn it happens to be. `None` for rooms saved before this existed.
    #[serde(default)]
    last_starter: Option<usize>,
    /// Member tokens of everyone who has gone first this round - the "bag" in
    /// `pick_starter`. A new deal draws its starter at random from the seated
    /// players not in here, and empties it once everyone seated has had a
    /// turn. Tokens, not seats, because seats are shuffled every deal. Never
    /// sent to clients. `#[serde(default)]`: older rooms start a fresh round.
    #[serde(default)]
    started: Vec<String>,
    /// Web Push subscriptions by member token - the token, not the seat, is
    /// the person, so a subscription survives seat reshuffles. Persisted
    /// (the server scales to zero between turns) but never sent to clients:
    /// `RoomSnapshot` doesn't carry it.
    #[serde(default)]
    push_subs: HashMap<String, push::PushSubscription>,
    /// States the table can be taken back to, newest last. See [`UndoPoint`]
    /// and `record_undo_point`. Persisted, so an undo survives the server
    /// sleeping between turns, but never sent to clients: a stored state holds
    /// every hand and the deck order. `RoomSnapshot::undo_seat` says only who
    /// may undo.
    #[serde(default)]
    undo: Vec<UndoPoint>,
    /// Lasting player profile (`players.id`) by member token, so finished
    /// games can be credited to the person (see `profiles`). Keyed by token,
    /// like `push_subs`, because the token is the member. Never sent to
    /// clients.
    #[serde(default)]
    profiles: HashMap<String, i64>,
    /// The UTC day whose challenge deal this room is playing (`daily`), or
    /// `None` for an ordinary deal. A new deal in the room is an ordinary one.
    #[serde(default)]
    daily: Option<String>,
}

/// The game as it was just before `seat` made a move that revealed nothing.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct UndoPoint {
    seat: usize,
    game: GameState,
}

/// Enough for a whole turn (play, Jester choice, discard) with room to spare,
/// while keeping the persisted room small - each point is a full game state.
const UNDO_DEPTH: usize = 5;

impl Room {
    /// Whether this member has at least one open connection right now.
    fn is_live(&self, member: &Member) -> bool {
        !member.token.is_empty() && self.live.get(&member.token).is_some_and(|&n| n > 0)
    }

    /// Appends a chat message from `seat`.
    ///
    /// The sender must actually be in the roster - the seat arrives from a
    /// query param, so an arbitrary one must not be able to post. Empty or
    /// whitespace-only messages are dropped rather than stored.
    fn push_chat(&mut self, seat: usize, text: &str) {
        let Some(member) = self.members.iter().find(|m| m.seat == seat) else {
            return;
        };
        let name = member.name.clone();

        // `chars().take()` rather than byte slicing: `&text[..CHAT_MAX_LEN]`
        // panics if the boundary lands inside a multi-byte character.
        let text: String = text.trim().chars().take(CHAT_MAX_LEN).collect();
        if text.is_empty() {
            return;
        }

        self.chat.push(ChatMessage { seat, name, text, at: now_millis() });
        if self.chat.len() > CHAT_CAP {
            let excess = self.chat.len() - CHAT_CAP;
            self.chat.drain(0..excess);
        }
    }
}

/// What clients receive: the shared game plus the full room roster, so
/// spectators (members seated beyond the player count) are visible too.
#[derive(Clone, Serialize, Debug)]
struct RoomSnapshot {
    id: String,
    game: GameState,
    members: Vec<MemberView>,
    /// The receiving connection's own seat, or `None` for a spectator or an
    /// anonymous reader. Filled in per-connection by [`redact_for`].
    ///
    /// Without this the client only knows the seat it was given at join, which
    /// a re-deal can move - it would keep rendering someone else's position as
    /// its own. The server already resolves the seat from the token, so this
    /// just tells the client what the server already decided.
    you: Option<usize>,
    #[serde(default)]
    chat: Vec<ChatMessage>,
    /// The seat that may take its last move back right now, if any. Public so
    /// the whole table can see an undo is possible, not just its owner.
    undo_seat: Option<usize>,
    /// The deal's seed, as text (JavaScript would round the number), for
    /// `GET /api/game/{id}/replay/{seed}` - only once the game is over, since
    /// while it runs the seed would reveal every shuffle.
    #[serde(default)]
    replay_seed: Option<String>,
    /// The day, when this is that day's challenge deal (see `daily`).
    #[serde(default)]
    daily: Option<String>,
}

/// Stand-in for a card the viewer is not entitled to see.
///
/// Card ids are handed out in deck-construction order, so a real id identifies
/// a card as precisely as its face does — the placeholder takes a synthetic id
/// from the top of the range instead. Only the *count* of these ever reaches
/// the UI, and the id is derived from the position so a redacted snapshot is
/// byte-stable: the client compares snapshot JSON to decide whether anything
/// moved, and ids that churned would make every frame look like a change.
fn face_down(index: usize) -> Card {
    Card {
        suit: None,
        rank: Rank::Joker,
        id: u32::MAX - index as u32,
    }
}

/// The view of a room that `seat` is entitled to. `None` sees no hidden cards
/// at all, which is what an anonymous reader gets.
///
/// What is hidden, and why the UI doesn't miss it:
/// * **Other players' hands** — the client only ever reads `.length` for these
///   (the roster count and the draw-animation total).
/// * **Tavern deck** — the count is public; the order *is* the next few draws.
/// * **Castle deck order** — which enemies remain in the tier is public and the
///   UI shows them, but it filters and sorts them itself, so the shuffled order
///   (i.e. which enemy comes next) never needs to leave the server.
/// * **Discard pile** — only its count is shown; what's left after a Hearts
///   heal would say which cards went under the Tavern.
///
/// Note the seat is self-asserted on the WebSocket, so this defends against
/// reading another player's hand out of your own client — not against someone
/// deliberately connecting as a seat that isn't theirs. Closing that needs a
/// per-seat token issued at join; see todo.md.
fn redact_for(snapshot: &RoomSnapshot, seat: Option<usize>) -> RoomSnapshot {
    let mut view = snapshot.clone();
    view.you = seat;

    for (i, player) in view.game.players.iter_mut().enumerate() {
        if Some(i) != seat {
            player.hand = (0..player.hand.len()).map(face_down).collect();
        }
    }

    view.game.tavern_deck = (0..view.game.tavern_deck.len()).map(face_down).collect();

    // Sorting by id is a canonical order unrelated to the shuffle, so it
    // reveals nothing about draw order while keeping the tier strip intact.
    view.game.castle_deck.sort_by_key(|c| c.id);

    // A Hearts heal shuffles the pile and moves some of it face down under the
    // Tavern; the pile that's left would say exactly which cards went. That
    // matters more now that a heal can be undone - seeing which cards come
    // back and then taking the play back would be a free peek. The UI only
    // shows the count (every discard is still in the game log).
    view.game.discard_pile = (0..view.game.discard_pile.len()).map(face_down).collect();

    // The seed and the RNG state reproduce every shuffle: with them a client
    // could rebuild the deck order and every hidden hand. The page only uses
    // `seed` to notice a new deal, so it gets a one-way fingerprint instead.
    view.game.seed = deal_fingerprint(view.game.seed);
    view.game.rng = GameRng::default();

    view
}

/// Stands in for a deal's seed in what clients see: the same for one deal,
/// different between deals, and no help in recovering the seed (SHA-256).
/// Kept under 2^53 so JavaScript reads it exactly.
fn deal_fingerprint(seed: u64) -> u64 {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(seed.to_le_bytes());
    let mut first = [0u8; 8];
    first.copy_from_slice(&digest[..8]);
    u64::from_le_bytes(first) >> 11
}

fn snapshot(room: &Room) -> RoomSnapshot {
    // Keep roster player names authoritative from the game state. Spectator
    // names live only in the members list, so they are untouched here.
    let mut members: Vec<MemberView> = room.members.iter().map(MemberView::from).collect();
    for (i, player) in room.game.players.iter().enumerate() {
        if let Some(m) = members.iter_mut().find(|m| m.seat == i) {
            m.name = player.name.clone();
        }
    }
    RoomSnapshot {
        id: room.id.clone(),
        game: room.game.clone(),
        members,
        // Filled in by redact_for, which is the only place that knows who is
        // being sent to.
        you: None,
        chat: room.chat.clone(),
        undo_seat: room.undo.last().map(|point| point.seat),
        // Today's challenge keeps its seed secret until the day is over: every
        // table that day plays the same deal.
        replay_seed: (room.game.status != GameStatus::InProgress && room.daily.as_deref() != Some(daily::today().as_str()))
            .then(|| room.game.seed.to_string()),
        daily: room.daily.clone(),
    }
}

/// Mixed into a deal's seed to give the seating its own random stream, so
/// shuffling seats never disturbs the deck order the seed already fixed.
/// Any value works; changing it only changes future seatings.
const SEATING_SALT: u64 = 0x5EA7_ED00_C0FF_EE01;

/// Reseats the room for a new deal of `player_count` seats.
///
/// Who plays: the host, then whoever is connected right now, then the newest
/// arrivals. A re-deal can have fewer seats than the room has people, and the
/// old behaviour just kept whoever happened to hold seats `0..player_count` -
/// so someone who had been spectating for hours stayed in, while the person
/// who arrived to play sat out.
///
/// Where they sit: shuffled with `rng`, so the turn order changes every deal
/// instead of being the same table every game. Spectators follow in the same
/// priority order, from `player_count` up.
///
/// Seats move, members don't: identity lives on the token, so a player keeps
/// their seat *token* and simply learns their new seat number from
/// `RoomSnapshot::you`.
fn reassign_seats(room: &mut Room, player_count: usize, rng: &mut GameRng) {
    let mut order: Vec<usize> = (0..room.members.len()).collect();
    order.sort_by_key(|&i| {
        let m = &room.members[i];
        // Recency alone let a member who had left - often a stale seat from
        // an earlier join on another device - outrank someone at the table.
        // `!` puts true at 0; Reverse makes a higher joined_seq sort earlier.
        (!m.host, !room.is_live(m), std::cmp::Reverse(m.joined_seq))
    });

    // Player seats in a random order; the first members in `order` take them.
    // Shuffling all of them, not just the filled ones, also moves which seats
    // are left empty for latecomers.
    let mut player_seats: Vec<usize> = (0..player_count).collect();
    rng.shuffle(&mut player_seats);

    // Old seat -> new seat, built before anything moves.
    let mut moved: HashMap<usize, usize> = HashMap::new();
    for (position, &member_index) in order.iter().enumerate() {
        let new_seat = player_seats.get(position).copied().unwrap_or(position);
        moved.insert(room.members[member_index].seat, new_seat);
        room.members[member_index].seat = new_seat;
    }

    // Chat outlives a deal, and every message records the seat that sent it.
    // Leaving those pointing at a seat number whose occupant just changed
    // would re-attribute old messages to whoever inherited the seat - the
    // client decides which messages are "yours" by exactly this comparison.
    // Keeping this pointer accurate is also what lets `SetName` rename an
    // author's past messages.
    for message in room.chat.iter_mut() {
        if let Some(&new_seat) = moved.get(&message.seat) {
            message.seat = new_seat;
        }
    }
}

/// Puts whoever went first in the game being replaced into `started`, and
/// returns their token. Runs before seats move, while `last_starter` still
/// names their seat. A legacy member with no token can't be tracked and is
/// skipped.
fn credit_last_starter(room: &mut Room) -> Option<String> {
    let seat = room.last_starter?;
    let token = room.members.iter().find(|m| m.seat == seat && !m.token.is_empty())?.token.clone();
    room.started.retain(|t| t != &token);
    room.started.push(token.clone());
    Some(token)
}

/// Draws who goes first from a bag: a random seated player who hasn't
/// started yet this round. Once everyone seated has started, the bag refills
/// and a new round begins - without the person who just went, so nobody
/// starts twice in a row. Random every deal, yet nobody starts twice before
/// everyone has started once.
///
/// Only seats with someone in them are drawn: an empty seat waits for a
/// joiner, and starting the game on it would stall the table. `None` when no
/// seat is filled, and the caller keeps `GameState::new`'s pick.
fn pick_starter(room: &mut Room, player_count: usize, previous: Option<&str>, rng: &mut GameRng) -> Option<usize> {
    let mut seated: Vec<(usize, String)> = room
        .members
        .iter()
        .filter(|m| m.seat < player_count)
        .map(|m| (m.seat, m.token.clone()))
        .collect();
    // Sorted so the same seed always draws the same seat.
    seated.sort();

    // A member with no token (a legacy seat) can't be tracked, so is always in.
    let not_started = |(_, token): &&(usize, String)| token.is_empty() || !room.started.contains(token);
    let mut eligible: Vec<usize> = seated.iter().filter(not_started).map(|(seat, _)| *seat).collect();
    if eligible.is_empty() {
        room.started.clear();
        eligible = seated.iter().filter(|(_, token)| Some(token.as_str()) != previous).map(|(seat, _)| *seat).collect();
        if eligible.is_empty() {
            // Solo, or only the previous starter is seated.
            eligible = seated.iter().map(|(seat, _)| *seat).collect();
        }
    }
    eligible.get(rng.pick(eligible.len())?).copied()
}

/// A new deal seeded from the OS's secure random source (`rand`'s thread
/// generator, reseeded from the OS). `GameState::new` seeds from the clock,
/// which someone could guess from when a game began; live deals never use it.
fn fresh_game(num_players: u32) -> GameState {
    GameState::new_with_seed(rand::random(), num_players)
}

/// Deals a brand-new game with `num_players`, seeding each seat's name from the
/// room roster so returning players keep their identity across restarts.
/// Members seated past the new player count automatically become spectators.
fn deal_new_game(room: &mut Room, num_players: u32) {
    // Only a room's first deal can be the day's challenge.
    room.daily = None;
    let player_count = num_players.clamp(1, 4) as usize;
    let mut game = fresh_game(player_count as u32);
    // Seating and the starter come from the deal's own seed, so a deal is
    // reproducible from it end to end, like everything else in the game.
    let mut seating = GameRng::new(game.seed ^ SEATING_SALT);

    let previous = credit_last_starter(room);
    reassign_seats(room, player_count, &mut seating);
    if let Some(starter) = pick_starter(room, player_count, previous.as_deref(), &mut seating) {
        game.current_player_index = starter;
    }
    room.last_starter = Some(game.current_player_index);

    for (i, player) in game.players.iter_mut().enumerate() {
        player.name = room.members.iter().find(|m| m.seat == i).map(|m| m.name.clone()).unwrap_or_default();
    }
    room.game = game;
    // Nothing from the old deal can be undone into the new one.
    room.undo.clear();
}

/// Claims a seat for a new joiner. Prefers a random free player seat; when the
/// game is full the joiner watches instead, receiving a monotonic seat at or
/// above the player count. Returns the seat and whether it is a player seat.
/// Next arrival number for a room. Members are never removed, so this only
/// ever grows.
fn next_joined_seq(room: &Room) -> u64 {
    room.members.iter().map(|m| m.joined_seq).max().map_or(0, |max| max + 1)
}

/// Index of a legacy member this joiner should take over, if any.
///
/// Rooms persisted before seat tokens existed load their members with an empty
/// token, which authenticates nobody - so those player seats are held forever
/// by people who can never connect as them. Such a seat is up for grabs:
/// a joiner whose name matches the legacy member reclaims it first (that is
/// almost certainly the same person coming back), and otherwise any legacy
/// player seat is used before the joiner is turned into a spectator. A genuinely
/// free seat still wins over a non-matching legacy one, so a reclaim never
/// displaces a seat someone might still come back for when it isn't needed.
fn legacy_member_to_reclaim(room: &Room, name: Option<&str>, has_free_seat: bool) -> Option<usize> {
    let player_count = room.game.players.len();
    let is_legacy_player = |m: &Member| m.token.is_empty() && m.seat < player_count;

    let wanted = name.map(str::trim).filter(|n| !n.is_empty());
    if let Some(wanted) = wanted {
        if let Some(i) = room
            .members
            .iter()
            .position(|m| is_legacy_player(m) && m.name.trim().eq_ignore_ascii_case(wanted))
        {
            return Some(i);
        }
    }
    if has_free_seat {
        return None;
    }
    room.members.iter().position(is_legacy_player)
}

fn claim_seat(room: &mut Room, name: Option<String>) -> (usize, bool, String) {
    // Recorded before either branch pushes a Member, so it reflects the room
    // as it was before this join - i.e. whether anyone was here already.
    let is_first_ever_member = room.members.is_empty();
    let joined_seq = next_joined_seq(room);
    let player_count = room.game.players.len();
    let taken: HashSet<usize> = room.members.iter().map(|m| m.seat).collect();
    let free: Vec<usize> = (0..player_count).filter(|s| !taken.contains(s)).collect();

    if let Some(i) = legacy_member_to_reclaim(room, name.as_deref(), !free.is_empty()) {
        // Take over the legacy member in place: same seat, and the host flag
        // carries over so a migrated room keeps someone able to re-deal. It is
        // a fresh arrival as far as re-deal ordering is concerned.
        let token = new_token();
        let member = &mut room.members[i];
        member.token = token.clone();
        member.joined_seq = joined_seq;
        if let Some(provided_name) = name {
            member.name = provided_name.clone();
            if let Some(player) = room.game.players.get_mut(member.seat) {
                player.name = provided_name;
            }
        }
        return (member.seat, true, token);
    }

    if let Some(&seat) = free.choose(&mut rand::rng()) {
        let token = new_token();
        room.members.push(Member {
            seat,
            name: name.clone().unwrap_or_default(),
            host: is_first_ever_member,
            token: token.clone(),
            joined_seq,
        });
        if let Some(provided_name) = name {
            if let Some(player) = room.game.players.get_mut(seat) {
                player.name = provided_name;
            }
        }
        (seat, true, token)
    } else {
        // All player seats are taken: this member watches the game.
        let seat = room.members.iter().map(|m| m.seat).max().map_or(player_count, |m| m + 1);
        let token = new_token();
        room.members.push(Member {
            seat,
            name: name.unwrap_or_default(),
            host: is_first_ever_member,
            token: token.clone(),
            joined_seq,
        });
        (seat, false, token)
    }
}

fn idle_timeout() -> Duration {
    let minutes = std::env::var("IDLE_TIMEOUT_MINUTES")
        .ok()
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(2.0);
    Duration::from_secs((minutes * 60.0).max(1.0) as u64)
}

fn touch(last_activity: &Arc<RwLock<Instant>>) {
    *last_activity.write().unwrap() = Instant::now();
}

fn generate_game_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let mut rng = rand::rng();
    (0..6).map(|_| ALPHABET[rng.random_range(0..ALPHABET.len())] as char).collect()
}

/// Seats 0..player_count are game players; this writes the occupied masks for
/// the legacy column (kept for compatibility with existing snapshots).
fn occupied_seats_json(room: &Room) -> String {
    let occupied: Vec<bool> = (0..room.game.players.len())
        .map(|i| room.members.iter().any(|m| m.seat == i))
        .collect();
    serde_json::to_string(&occupied).unwrap()
}

/// Saves the room. A failure is logged, not raised: the change has already
/// been applied in memory and sent to the table, so there is nothing to undo,
/// but a room that didn't save is lost when the server next sleeps - which is
/// exactly what an error in the log has to tell someone (Standards 1.1, 5.1).
/// It used to be discarded silently.
async fn persist_room(db: &SqlitePool, room: &Room) {
    let room_json = serde_json::to_string(room).unwrap();
    let saved = sqlx::query(
        "INSERT INTO games (id, state_json, occupied_seats, updated_at) VALUES (?1, ?2, ?3, CURRENT_TIMESTAMP) \
         ON CONFLICT(id) DO UPDATE SET state_json = excluded.state_json, occupied_seats = excluded.occupied_seats, updated_at = CURRENT_TIMESTAMP",
    )
    .bind(&room.id)
    .bind(&room_json)
    .bind(occupied_seats_json(room))
    .execute(db)
    .await;
    if let Err(error) = saved {
        tracing::error!(room_id = %room.id, "could not save the room; it will be lost if the server stops: {error}");
    }
}

/// Appends an action to `game_history`. Logged on failure, like
/// `persist_room`: the game goes on, but its history has a gap.
async fn record_history(db: &SqlitePool, game_id: &str, action_type: &str, action: &GameAction, game: &GameState) {
    let action_json = serde_json::to_string(action).unwrap();
    insert_history_row(db, game_id, action_type, &action_json, game).await;
}

/// Records a deal's starting state, which a replay starts from
/// (`replay.rs`). Called when a room is created and after every
/// `NewGame`/`Reset`.
async fn record_deal(db: &SqlitePool, game_id: &str, game: &GameState) {
    match serde_json::to_string(game) {
        Ok(state_json) => insert_history_row(db, game_id, replay::DEAL_ROW, &state_json, game).await,
        Err(error) => tracing::error!(room_id = %game_id, "could not serialize a deal for its replay: {error}"),
    }
}

/// Brings the database up to this build's schema.
///
/// A database may hold migrations this build doesn't know: rolling back to an
/// older image after a newer one migrated it. sqlx refuses to start then,
/// which would leave the site down until a newer image ships, so they are
/// ignored. Safe because migrations only ever add (CLAUDE.md, "Migrations are
/// forever"): an older build simply doesn't use the newer tables and columns.
async fn run_migrations(pool: &SqlitePool) -> Result<(), sqlx::migrate::MigrateError> {
    let mut migrator = sqlx::migrate!("./migrations");
    migrator.set_ignore_missing(true);
    migrator.run(pool).await
}

/// One `game_history` row, under `game`'s seed and rules version. A failure
/// is logged, not raised: the table plays on and only the history misses it.
async fn insert_history_row(db: &SqlitePool, game_id: &str, action_type: &str, action_json: &str, game: &GameState) {
    let recorded = sqlx::query(
        "INSERT INTO game_history (game_id, action_type, action_json, seed, version) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(game_id)
    .bind(action_type)
    .bind(action_json)
    .bind(game.seed as i64)
    .bind(game.version as i64)
    .execute(db)
    .await;
    if let Err(error) = recorded {
        tracing::error!(room_id = %game_id, action_type, "could not record an action in game_history: {error}");
    }
}

/// Loads every persisted room at startup.
///
/// The query is allowed to panic. Failing it means the database is unreadable
/// as a whole - and starting anyway is worse than not starting, because the
/// server would come up believing it has no rooms and `persist_room`'s
/// `ON CONFLICT DO UPDATE` would then overwrite rooms that were merely
/// unreadable. A transient read failure would become permanent data loss.
/// Every other startup step (data dir, pool, migrations) already `expect`s.
///
/// An individual row is different: one unparseable room must not stop the
/// server, so it is skipped - but loudly. The silent version hid a nasty
/// failure mode: adding a required (non-`serde(default)`) field to `Room`
/// makes every stored room fail this parse, fall through the legacy branch,
/// and vanish on the next boot with nothing in the logs.
/// Runs the retention sweep (`retention.rs`) and logs what it removed. With
/// `state`, rooms it deleted are dropped from memory as well. A failure is
/// logged and the server carries on: nothing is lost by sweeping later.
async fn run_retention_sweep(db: &SqlitePool, state: Option<&AppState>) {
    match retention::sweep(db, "now").await {
        Ok(swept) => {
            if let Some(state) = state {
                let mut rooms = state.rooms.write().unwrap();
                let mut broadcasts = state.broadcasts.write().unwrap();
                for id in &swept.rooms {
                    rooms.remove(id);
                    broadcasts.remove(id);
                }
            }
            tracing::info!(
                rooms = swept.rooms.len(),
                history = swept.history,
                results = swept.results,
                players = swept.players,
                "retention sweep: removed data older than {}",
                retention::RETENTION
            );
        }
        Err(error) => tracing::error!("retention sweep failed; it will run again at the next start or in a day: {error}"),
    }
}

async fn load_rooms(db: &SqlitePool) -> HashMap<String, Room> {
    let rows: Vec<(String, String, String)> =
        sqlx::query_as("SELECT id, state_json, occupied_seats FROM games")
            .fetch_all(db)
            .await
            .expect("Failed to load rooms from the database");

    let mut rooms = HashMap::new();
    let mut skipped = 0usize;
    for (id, state_json, seats_json) in rows {
        if let Ok(room) = serde_json::from_str::<Room>(&state_json) {
            rooms.insert(id, room);
        } else if let Ok(game) = serde_json::from_str::<GameState>(&state_json) {
            // Legacy snapshot (pre-room): rebuild the roster from the seat map.
            let seats: Vec<bool> = serde_json::from_str(&seats_json)
                .unwrap_or_else(|_| game.players.iter().map(|p| !p.name.is_empty()).collect());
            let members = game
                .players
                .iter()
                .enumerate()
                .filter_map(|(i, p)| {
                    seats.get(i).copied().unwrap_or(false).then_some((i, p))
                })
                // The lowest occupied seat becomes host. These rooms predate the
                // host field entirely, so there is no real "who joined first" to
                // recover - this just picks a consistent, non-arbitrary member
                // rather than leaving every migrated room without a host (and
                // therefore unable to ever start a new deal).
                .enumerate()
                .map(|(order, (i, p))| Member {
                    seat: i,
                    name: p.name.clone(),
                    host: order == 0,
                    // Predates tokens; nobody can authenticate as these seats.
                    // A joiner reclaims them - see legacy_member_to_reclaim.
                    token: String::new(),
                    // No arrival order was recorded; seat order is the only
                    // approximation available.
                    joined_seq: i as u64,
                })
                .collect();
            rooms.insert(
                id.clone(),
                Room {
                    id,
                    members,
                    game,
                    chat: Vec::new(),
                    live: HashMap::new(),
                    last_starter: None,
                    started: Vec::new(),
                    push_subs: HashMap::new(),
                    undo: Vec::new(),
                    profiles: HashMap::new(),
                    daily: None,
                },
            );
        } else {
            // Neither a Room nor a legacy GameState. Keep serving the rooms
            // that did load, but never drop one without saying so - the row
            // itself is left untouched in the database for inspection.
            skipped += 1;
            tracing::error!(
                room_id = %id,
                "could not deserialize stored room; skipping it. The row is left \
                 in the database. If this fires for every room, a required field \
                 was probably added to Room without #[serde(default)]."
            );
        }
    }
    if skipped > 0 {
        tracing::error!("skipped {} unreadable room(s) at startup", skipped);
    }
    rooms
}

/// Every API and socket route, without the static-file fallback. Split out of
/// `main` so tests can drive the real routing, extraction and status codes -
/// not just call the handler functions - and stand the socket up on a port.
/// The header every POST must carry, and its value.
///
/// The profile cookie is sent with any request to this site, including one a
/// page on another site triggers. A cross-site form can't add a header, and a
/// cross-site `fetch` that adds one needs a CORS preflight this server never
/// grants, so requiring it stops other sites acting with a visitor's cookie
/// (Standards 4.2).
pub const APP_HEADER: (&str, &str) = ("x-requested-with", "king-killer");

async fn require_app_header(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    let carries_it = req.headers().get(APP_HEADER.0).is_some_and(|value| value == APP_HEADER.1);
    if req.method() == axum::http::Method::POST && !carries_it {
        return api_error(axum::http::StatusCode::FORBIDDEN, "Missing the X-Requested-With header").into_response();
    }
    next.run(req).await
}

/// The whole site: the API, the built page for every other path, and the
/// security headers on every response, the page included (Standards 4.10).
fn app_router(state: AppState, dist_dir: &str) -> Router {
    api_router(state)
        .fallback_service(ServeDir::new(dist_dir).not_found_service(ServeFile::new(format!("{dist_dir}/index.html"))))
        .layer(axum::middleware::from_fn(security_headers))
}

/// What the page may load. Everything comes from this origin: the built
/// scripts and styles (no inline ones - a Vite build needs none), the card
/// images (plus `data:` for the small inline ones), the manifest and service
/// worker, and the API and its socket. `connect-src` names the socket's
/// `ws:`/`wss:` origin explicitly, since older Safari doesn't count it as
/// `'self'`. Nothing may frame the page.
fn content_security_policy(host: &str) -> String {
    format!(
        "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' data:; font-src 'self'; \
         connect-src 'self' wss://{host} ws://{host}; manifest-src 'self'; worker-src 'self'; \
         object-src 'none'; base-uri 'self'; form-action 'self'; frame-ancestors 'none'"
    )
}

async fn security_headers(req: axum::extract::Request, next: axum::middleware::Next) -> axum::response::Response {
    use axum::http::{HeaderValue, header};
    // Only for the CSP's socket origin. A made-up Host can only loosen the
    // policy sent back to whoever made it up.
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok())
        .filter(|value| value.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | ':' | '[' | ']')))
        .unwrap_or("localhost")
        .to_string();
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    if let Ok(csp) = HeaderValue::from_str(&content_security_policy(&host)) {
        headers.insert(header::CONTENT_SECURITY_POLICY, csp);
    }
    // A year; browsers ignore it over plain http (local development).
    headers.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("strict-origin-when-cross-origin"));
    res
}

/// Who a request is from, for rate limits. Fly's proxy sets `Fly-Client-IP`
/// (and overwrites any a client sends); without it - local development, the
/// tests - everyone shares one bucket.
fn client_key(req: &axum::extract::Request) -> String {
    req.headers()
        .get("fly-client-ip")
        .and_then(|value| value.to_str().ok())
        .unwrap_or("unknown")
        .to_string()
}

/// Rate limits for creating and joining rooms (`limits.rs`): 429 with
/// `Retry-After` past the limit.
async fn rate_limit(
    State(state): State<AppState>,
    req: axum::extract::Request,
    next: axum::middleware::Next,
) -> axum::response::Response {
    let path = req.uri().path();
    let limiter = match (req.method() == axum::http::Method::POST, path) {
        (true, "/api/game") => Some(&state.limits.create_room),
        (true, p) if p.starts_with("/api/game/") && p.ends_with("/join") => Some(&state.limits.join_room),
        (true, "/api/profile/link") => Some(&state.limits.link_device),
        _ => None,
    };
    if let Some(limiter) = limiter
        && let Err(wait) = limiter.check(&client_key(&req), Instant::now())
    {
        let mut res = api_error(axum::http::StatusCode::TOO_MANY_REQUESTS, "Too many requests - please wait a moment and try again")
            .into_response();
        res.headers_mut().insert(axum::http::header::RETRY_AFTER, limits::retry_after_seconds(wait).into());
        return res;
    }
    next.run(req).await
}

#[derive(Serialize, Debug)]
struct Health {
    status: &'static str,
    /// The commit this build came from (`GIT_COMMIT`, set at build time), so
    /// a deployment can be checked against what was meant to ship.
    commit: String,
}

/// `GET /api/health`: needs no seat and touches nothing slow - just a trivial
/// query to prove the database answers (Standards 5.3, 16.2). Deliberately
/// does not count as activity, or the platform's checks would keep the server
/// from ever going idle.
async fn health(State(state): State<AppState>) -> Result<Json<Health>, ApiErrorResponse> {
    let commit = std::env::var("GIT_COMMIT").unwrap_or_else(|_| "unknown".to_string());
    match tokio::time::timeout(Duration::from_secs(2), sqlx::query("SELECT 1").execute(&state.db)).await {
        Ok(Ok(_)) => Ok(Json(Health { status: "ok", commit })),
        Ok(Err(error)) => {
            tracing::error!("health check: the database failed: {error}");
            Err(api_error(axum::http::StatusCode::SERVICE_UNAVAILABLE, "The database is not answering"))
        }
        Err(_) => {
            tracing::error!("health check: the database took over 2 seconds");
            Err(api_error(axum::http::StatusCode::SERVICE_UNAVAILABLE, "The database is not answering"))
        }
    }
}

/// No CORS layer: the page and the API share one origin (the API serves the
/// page, and Vite forwards /api in development), so no other origin needs it.
fn api_router(state: AppState) -> Router {
    Router::new()
        .route("/api/health", get(health))
        .route("/api/game", post(create_game_route))
        .route("/api/game/{id}", get(get_game))
        .route("/api/game/{id}/join", post(join_game_route))
        .route("/api/game/{id}/push", post(set_push_subscription))
        .route("/api/game/{id}/replay/{seed}", get(get_replay))
        .route("/api/game/{id}/review/{seed}", get(get_review))
        .route("/api/push/key", get(push_key))
        .route("/api/leaderboard", get(get_leaderboard))
        .route("/api/daily", get(get_daily))
        .route("/api/puzzle", post(lab::play))
        .route("/api/profile/stats", get(get_my_stats))
        .route("/api/profile/link-code", post(create_link_code_route))
        .route("/api/profile/link", post(redeem_link_route))
        .route("/api/ws/{id}", get(ws_handler))
        .layer(axum::middleware::from_fn_with_state(state.clone(), rate_limit))
        .layer(axum::middleware::from_fn(require_app_header))
        .with_state(state)
}

/// `create_game`, plus linking the creator to their lasting profile (and
/// issuing its cookie). Kept apart so the game logic stays testable without
/// cookies.
async fn create_game_route(
    State(state): State<AppState>,
    jar: CookieJar,
    Json(payload): Json<CreateGameRequest>,
) -> Result<(CookieJar, Json<GameResponse>), ApiErrorResponse> {
    let name = payload.player_name.clone();
    let Json(response) = create_game(State(state.clone()), Json(payload)).await?;
    let jar = link_profile(&state, jar, &response.id, &response.token, name.as_deref()).await;
    Ok((jar, Json(response)))
}

/// `join_game_seat`, plus linking the joiner to their lasting profile.
///
/// A browser whose profile already holds a seat here gets that seat back
/// instead of a second one: with no token in the page, joining again is how a
/// player comes back from another tab or after clearing nothing at all.
async fn join_game_route(
    Path(id): Path<String>,
    State(state): State<AppState>,
    jar: CookieJar,
    Json(payload): Json<JoinRequest>,
) -> Result<(CookieJar, Json<JoinResponse>), ApiErrorResponse> {
    if let Some(token) = member_token_for(&state, &id, None, &jar).await {
        let rooms = state.rooms.read().unwrap();
        if let Some(seat) = rooms.get(&id).and_then(|room| seat_for_token(room, Some(&token))) {
            let spectator = rooms.get(&id).is_some_and(|room| seat >= room.game.players.len());
            return Ok((jar, Json(JoinResponse { seat_index: seat, token, spectator })));
        }
    }
    let name = payload.name.clone();
    let Json(response) = join_game_seat(Path(id.clone()), State(state.clone()), Json(payload)).await?;
    let jar = link_profile(&state, jar, &id, &response.token, name.as_deref()).await;
    Ok((jar, Json(response)))
}

/// The member a request is acting as in room `room_id`, by token.
///
/// The browser's profile cookie decides it: the member linked to that
/// profile in this room. `legacy_token` is a seat token a page saved before
/// tokens were kept out of the browser; a valid one is accepted (and its
/// member linked to the cookie's profile, so it's never needed again).
async fn member_token_for(state: &AppState, room_id: &str, legacy_token: Option<&str>, jar: &CookieJar) -> Option<String> {
    if let Some(token) = legacy_token.filter(|t| !t.is_empty()) {
        let valid = state.rooms.read().unwrap().get(room_id).is_some_and(|room| seat_for_token(room, Some(token)).is_some());
        if valid {
            link_existing_profile(state, room_id, token, jar).await;
            return Some(token.to_string());
        }
    }
    let player_id = match profiles::find_profile(&state.db, jar).await {
        Ok(found) => found?,
        Err(error) => {
            tracing::error!(room_id, "could not look up a player profile: {error}");
            return None;
        }
    };
    let rooms = state.rooms.read().unwrap();
    let room = rooms.get(room_id)?;
    // A profile normally holds one member per room; if an old room has
    // several (joined twice before seats followed profiles), take the lowest
    // seat, so the choice is stable.
    room.members
        .iter()
        .filter(|m| room.profiles.get(&m.token) == Some(&player_id))
        .min_by_key(|m| m.seat)
        .map(|m| m.token.clone())
}

/// Links a room member (by token) to the request's profile, creating the
/// profile and its cookie if there is none.
///
/// A failure is logged and the game goes on: the player can still play, and
/// only the leaderboard misses them for this game.
async fn link_profile(state: &AppState, jar: CookieJar, room_id: &str, token: &str, name: Option<&str>) -> CookieJar {
    match profiles::profile_for(&state.db, jar.clone(), name, new_token).await {
        Ok((player_id, jar)) => {
            let room = {
                let mut rooms = state.rooms.write().unwrap();
                rooms.get_mut(room_id).map(|room| {
                    room.profiles.insert(token.to_string(), player_id);
                    room.clone()
                })
            };
            if let Some(room) = room {
                persist_room(&state.db, &room).await;
            }
            jar
        }
        Err(error) => {
            tracing::error!(room_id, "could not link a player profile: {error}");
            jar
        }
    }
}

/// Links a member who joined before profiles existed, when their socket
/// arrives with a known profile cookie. Nothing to do if they're linked, or
/// the cookie names no profile (a socket can't set one).
async fn link_existing_profile(state: &AppState, room_id: &str, token: &str, jar: &CookieJar) {
    let linked = state.rooms.read().unwrap().get(room_id).is_some_and(|room| room.profiles.contains_key(token));
    if linked {
        return;
    }
    match profiles::find_profile(&state.db, jar).await {
        Ok(Some(player_id)) => {
            let room = {
                let mut rooms = state.rooms.write().unwrap();
                rooms.get_mut(room_id).map(|room| {
                    room.profiles.insert(token.to_string(), player_id);
                    room.clone()
                })
            };
            if let Some(room) = room {
                persist_room(&state.db, &room).await;
            }
        }
        Ok(None) => {}
        Err(error) => tracing::error!(room_id, "could not look up a player profile: {error}"),
    }
}

/// The profile at each player seat, in seat order.
fn seat_profiles(room: &Room) -> Vec<Option<i64>> {
    (0..room.game.players.len())
        .map(|seat| {
            room.members
                .iter()
                .find(|m| m.seat == seat)
                .and_then(|m| room.profiles.get(&m.token).copied())
        })
        .collect()
}

/// Keeps profiles in step with an action just applied: a rename reaches the
/// sender's profile, and a game that just finished is recorded. Failures are
/// logged, not raised - the table carries on, and only the leaderboard misses
/// out.
async fn sync_profiles(db: &SqlitePool, room: &Room, action: &GameAction, sender: Option<&str>, was_running: bool) {
    if let (GameAction::SetName { name, .. }, Some(sender)) = (action, sender)
        && let Some(&player_id) = room.profiles.get(sender)
        && let Err(error) = profiles::rename_profile(db, player_id, name).await
    {
        tracing::error!(room_id = %room.id, "could not rename a player profile: {error}");
    }
    if was_running
        && room.game.status != GameStatus::InProgress
        && let Err(error) = profiles::record_result(db, &room.id, &room.game, &seat_profiles(room)).await
    {
        tracing::error!(room_id = %room.id, "could not record a finished game: {error}");
    }
    if was_running
        && room.game.status != GameStatus::InProgress
        && let Some(day) = &room.daily
        && let Err(error) = daily::record(db, day, &room.id, &room.game, &seat_profiles(room)).await
    {
        tracing::error!(room_id = %room.id, "could not score a daily challenge: {error}");
    }
}

#[derive(Serialize, Debug)]
struct LinkCodeResponse {
    /// Shown to the player to type on the other device, e.g. `ABCD-EFGH`.
    code: String,
    expires_in_minutes: i64,
}

/// `POST /api/profile/link-code`: a one-time code for putting this browser's
/// profile on another device. Needs a profile - a browser gets one by creating
/// or joining a game.
async fn create_link_code_route(
    State(state): State<AppState>,
    jar: CookieJar,
) -> Result<Json<LinkCodeResponse>, ApiErrorResponse> {
    let internal = |error: sqlx::Error| {
        tracing::error!("could not issue a link code: {error}");
        api_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "Could not make a code right now - please try again")
    };
    let Some(player_id) = profiles::find_profile(&state.db, &jar).await.map_err(internal)? else {
        return Err(api_error(
            axum::http::StatusCode::BAD_REQUEST,
            "This device has no profile yet - create or join a game first",
        ));
    };
    let code = profiles::create_link_code(&state.db, player_id).await.map_err(internal)?;
    touch(&state.last_activity);
    Ok(Json(LinkCodeResponse { code, expires_in_minutes: profiles::LINK_CODE_MINUTES }))
}

#[derive(Deserialize)]
struct LinkRequest {
    code: String,
}

#[derive(Serialize, Debug)]
struct LinkResponse {
    /// Whose profile this device now uses.
    name: String,
}

/// `POST /api/profile/link`: puts this browser on the profile a link code was
/// made for. Seats it held under its own profile move to that one, so a game
/// it was in carries on. Results it earned under its own profile stay with
/// that profile - they aren't merged.
async fn redeem_link_route(
    State(state): State<AppState>,
    jar: CookieJar,
    Json(payload): Json<LinkRequest>,
) -> Result<(CookieJar, Json<LinkResponse>), ApiErrorResponse> {
    let internal = |error: sqlx::Error| {
        tracing::error!("could not link a device: {error}");
        api_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "Could not link this device right now - please try again")
    };
    let previous = profiles::find_profile(&state.db, &jar).await.map_err(internal)?;
    let Some((player_id, jar)) = profiles::redeem_link_code(&state.db, jar, &payload.code, new_token).await.map_err(internal)? else {
        return Err(api_error(
            axum::http::StatusCode::BAD_REQUEST,
            "That code didn't work. Check it, or make a new one - codes last 10 minutes and work once",
        ));
    };
    if let Some(previous) = previous.filter(|&p| p != player_id) {
        move_seats_to_profile(&state, previous, player_id).await;
    }
    let name = profiles::profile_name(&state.db, player_id).await.map_err(internal)?;
    touch(&state.last_activity);
    Ok((jar, Json(LinkResponse { name })))
}

/// Re-points every room member linked to profile `from` at profile `to`, and
/// saves the rooms that changed.
async fn move_seats_to_profile(state: &AppState, from: i64, to: i64) {
    let changed: Vec<Room> = {
        let mut rooms = state.rooms.write().unwrap();
        rooms
            .values_mut()
            .filter_map(|room| {
                let mut moved = false;
                for profile in room.profiles.values_mut().filter(|p| **p == from) {
                    *profile = to;
                    moved = true;
                }
                moved.then(|| room.clone())
            })
            .collect()
    };
    for room in &changed {
        persist_room(&state.db, room).await;
    }
}

/// Standings for 1 to 4 players. Anonymous: it shows names, never profiles.
async fn get_leaderboard(State(state): State<AppState>) -> Result<Json<Vec<profiles::Board>>, ApiErrorResponse> {
    touch(&state.last_activity);
    profiles::leaderboard(&state.db).await.map(Json).map_err(|error| {
        tracing::error!("could not read the leaderboard: {error}");
        api_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "The leaderboard is unavailable right now")
    })
}

/// This browser's own record (`profiles::player_stats`). `null` for a
/// browser with no profile yet - nothing to show, not an error. Read-only, so
/// it needs no `X-Requested-With`; the cookie limits it to the caller's own.
async fn get_my_stats(State(state): State<AppState>, jar: CookieJar) -> Result<Json<Option<profiles::PlayerStats>>, ApiErrorResponse> {
    touch(&state.last_activity);
    let internal = |error: sqlx::Error| {
        tracing::error!("could not read a player's stats: {error}");
        api_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "Your stats are unavailable right now")
    };
    let Some(player_id) = profiles::find_profile(&state.db, &jar).await.map_err(internal)? else {
        return Ok(Json(None));
    };
    profiles::player_stats(&state.db, player_id).await.map(|stats| Json(Some(stats))).map_err(internal)
}

/// A finished deal, move by move (`replay.rs`). Anyone with the room link
/// may watch it - but only once the game is over, since it shows every hand.
async fn get_replay(
    State(state): State<AppState>,
    Path((id, seed)): Path<(String, String)>,
) -> Result<Json<Vec<replay::Frame>>, ApiErrorResponse> {
    touch(&state.last_activity);
    let (id, seed) = open_deal(&state, &id, &seed).await?;
    finished_frames(&state, &id, seed).await.map(Json)
}

/// The best and worst move of a finished deal (`review.rs`): `200` once it is
/// ready, `202` while it is being made - the page asks again. Open to the same
/// people as the replay, under the same rules.
async fn get_review(
    State(state): State<AppState>,
    Path((id, seed)): Path<(String, String)>,
) -> Result<(axum::http::StatusCode, Json<review::ReviewResponse>), ApiErrorResponse> {
    use axum::http::StatusCode;
    touch(&state.last_activity);
    let (id, seed) = open_deal(&state, &id, &seed).await?;
    let unavailable = || api_error(StatusCode::INTERNAL_SERVER_ERROR, "This game's review is unavailable right now");
    let stored = review::stored(&state.db, &id, seed).await.map_err(|error| {
        tracing::error!(room_id = %id, "could not read a review: {error}");
        unavailable()
    })?;
    if let Some(review) = stored {
        return Ok((StatusCode::OK, Json(review::ReviewResponse::Ready(Box::new(review)))));
    }
    match state.reviews.job(&id, seed) {
        Some(review::Job::Failed) => return Err(unavailable()),
        Some(review::Job::Working) => {}
        None => {
            let frames = finished_frames(&state, &id, seed).await?;
            if !state.reviews.start(state.db.clone(), id, seed, frames) {
                return Err(api_error(StatusCode::SERVICE_UNAVAILABLE, "Too many games are being reviewed - please try again in a minute"));
            }
        }
    }
    Ok((StatusCode::ACCEPTED, Json(review::ReviewResponse::Working)))
}

/// Reads the room and deal from a replay or review address, refusing one of
/// today's challenge deals: they stay secret until tomorrow.
async fn open_deal(state: &AppState, id: &str, seed: &str) -> Result<(String, u64), ApiErrorResponse> {
    use axum::http::StatusCode;
    // Seeds are u64; they travel as text so JavaScript can't round them.
    let seed: u64 = seed.parse().map_err(|_| api_error(StatusCode::BAD_REQUEST, "That isn't a game number"))?;
    match daily::hidden_today(&state.db, seed).await {
        Ok(false) => Ok((id.to_uppercase(), seed)),
        Ok(true) => Err(api_error(StatusCode::CONFLICT, "Today's challenge replays open tomorrow")),
        Err(error) => Err(replay_unavailable(id, &error)),
    }
}

/// A finished deal's replay, or why there is none to show.
async fn finished_frames(state: &AppState, id: &str, seed: u64) -> Result<Vec<replay::Frame>, ApiErrorResponse> {
    use axum::http::StatusCode;
    match replay::load(&state.db, id, seed).await {
        Ok(replay::Replay::Ready(frames)) => Ok(frames),
        Ok(replay::Replay::NotFinished) => Err(api_error(StatusCode::CONFLICT, "The replay opens once this game is over")),
        Ok(replay::Replay::OldRules) => Err(api_error(StatusCode::GONE, "This game was played under older rules and can't be replayed")),
        Ok(replay::Replay::NotRecorded) => Err(api_error(StatusCode::NOT_FOUND, "No replay was recorded for this game")),
        Err(error) => Err(replay_unavailable(id, &error)),
    }
}

fn replay_unavailable(id: &str, error: &sqlx::Error) -> ApiErrorResponse {
    tracing::error!(room_id = %id, "could not load a replay: {error}");
    api_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "Replays are unavailable right now")
}

#[derive(Serialize)]
struct DailyResponse {
    day: String,
    boards: Vec<daily::Board>,
    /// The caller's own day and streak; `None` without a profile.
    mine: Option<daily::Mine>,
}

/// `GET /api/daily`: today's challenge boards, and how the caller is doing.
async fn get_daily(State(state): State<AppState>, jar: CookieJar) -> Result<Json<DailyResponse>, ApiErrorResponse> {
    touch(&state.last_activity);
    let internal = |error: sqlx::Error| {
        tracing::error!("could not read the daily challenge: {error}");
        api_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "Today's challenge is unavailable right now")
    };
    let day = daily::today();
    let boards = daily::boards(&state.db, &day).await.map_err(internal)?;
    let mine = match profiles::find_profile(&state.db, &jar).await.map_err(internal)? {
        Some(player) => Some(daily::mine(&state.db, player, &day).await.map_err(internal)?),
        None => None,
    };
    Ok(Json(DailyResponse { day, boards, mine }))
}

#[tokio::main]
async fn main() {
    tracing_subscriber::fmt::init();

    let data_dir = std::env::var("DATA_DIR").unwrap_or_else(|_| "./data".to_string());
    std::fs::create_dir_all(&data_dir).expect("Failed to create data directory");
    let db_url = format!("sqlite:{}/kingkiller.db?mode=rwc", data_dir);
    let pool = SqlitePoolOptions::new()
        .max_connections(5)
        .connect(&db_url)
        .await
        .expect("Failed to connect to SQLite");

    run_migrations(&pool).await.expect("Failed to run migrations");

    // `king-killer-api backfill-results [--apply] [--alias OLD=NEW]...`: a one-off that credits
    // games finished before the leaderboard existed, then exits (`backfill`).
    let args: Vec<String> = std::env::args().skip(1).collect();
    // `king-killer-api delete-room <ID> [--apply]`: removes one room, such as
    // a test room, then exits (`admin`).
    if args.first().map(String::as_str) == Some("delete-room") {
        let (id, apply) = match &args[1..] {
            [id] => (id.trim().to_uppercase(), false),
            [id, flag] if flag == "--apply" => (id.trim().to_uppercase(), true),
            _ => {
                eprintln!("usage: king-killer-api delete-room <ID> [--apply]");
                std::process::exit(2);
            }
        };
        let rooms = load_rooms(&pool).await;
        match admin::delete_room(&pool, &rooms, &id, apply).await {
            Ok(removal) => print!("{removal}"),
            Err(error) => {
                eprintln!("delete-room failed: {error}");
                std::process::exit(1);
            }
        }
        return;
    }

    if args.first().map(String::as_str) == Some("backfill-results") {
        let mut apply = false;
        let mut aliases = HashMap::new();
        let mut rest = args[1..].iter();
        while let Some(arg) = rest.next() {
            let alias = (arg == "--alias").then(|| rest.next().and_then(|a| backfill::parse_alias(a)));
            match (arg.as_str(), alias) {
                ("--apply", None) => apply = true,
                ("--alias", Some(Some((old, new)))) => {
                    aliases.insert(old, new);
                }
                _ => {
                    eprintln!("usage: king-killer-api backfill-results [--apply] [--alias OLD=NEW]...");
                    std::process::exit(2);
                }
            }
        }
        let rooms = load_rooms(&pool).await;
        match backfill::backfill(&pool, &rooms, apply, &aliases).await {
            Ok(report) => print!("{report}"),
            Err(error) => {
                eprintln!("backfill failed: {error}");
                std::process::exit(1);
            }
        }
        return;
    }

    // Before loading, so a room past the retention period is never served.
    run_retention_sweep(&pool, None).await;
    let loaded_rooms = load_rooms(&pool).await;
    tracing::info!("loaded {} rooms from database", loaded_rooms.len());

    let mut broadcasts = HashMap::new();
    for id in loaded_rooms.keys() {
        let (tx, _) = broadcast::channel(100);
        broadcasts.insert(id.clone(), tx);
    }

    let state = AppState {
        rooms: Arc::new(RwLock::new(loaded_rooms)),
        broadcasts: Arc::new(RwLock::new(broadcasts)),
        last_activity: Arc::new(RwLock::new(Instant::now())),
        db: pool,
        push: push::Vapid::from_env().map(Arc::new),
        limits: Arc::new(limits::Limits::default()),
        reviews: Arc::new(review::Reviews::default()),
    };
    if state.push.is_none() {
        tracing::info!("VAPID keys not configured; turn push notifications are off");
    }

    let idle_check_state = state.clone();
    tokio::spawn(async move {
        let timeout = idle_timeout();
        let mut check = tokio::time::interval(Duration::from_secs(5));
        loop {
            check.tick().await;
            let idle = idle_check_state.last_activity.read().unwrap().elapsed();
            if idle >= timeout {
                tracing::info!("idle for {:.0?}, shutting down", timeout);
                std::process::exit(0);
            }
        }
    });

    // The startup sweep covers a server that sleeps between games; this one
    // covers a server busy enough never to restart.
    let retention_state = state.clone();
    tokio::spawn(async move {
        let mut daily = tokio::time::interval(retention::SWEEP_INTERVAL);
        daily.tick().await; // the first tick is immediate; startup already swept
        loop {
            daily.tick().await;
            run_retention_sweep(&retention_state.db, Some(&retention_state)).await;
        }
    });

    let dist_dir = std::env::var("DIST_DIR").unwrap_or_else(|_| "frontend/dist".to_string());
    let app = app_router(state, &dist_dir);

    let port = std::env::var("PORT").unwrap_or_else(|_| "3000".to_string());
    let listener = tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await.unwrap();
    tracing::info!("listening on {}", listener.local_addr().unwrap());
    axum::serve(listener, app).await.unwrap();
}

#[derive(Serialize, Deserialize)]
struct CreateGameRequest {
    num_players: u32,
    player_name: Option<String>,
    /// Deal today's challenge for this table size instead of a random game.
    #[serde(default)]
    daily: bool,
}

#[derive(Serialize, Debug)]
struct GameResponse {
    id: String,
    state: RoomSnapshot,
    /// The creator's seat-0 token. Server-side only: never serialized, so it
    /// never reaches the page - the browser is identified by its profile
    /// cookie instead (`member_token_for`).
    #[serde(skip_serializing)]
    token: String,
}

#[derive(Serialize, Deserialize, Debug)]
#[serde(tag = "type", content = "payload")]
enum GameAction {
    /// Keepalive from the client, sent every 30s. Deliberately does NOT refresh
    /// the idle timer: the server is meant to scale to zero while nobody is
    /// actually playing, and the client reconnects transparently. It only keeps
    /// the socket itself from being dropped by an intermediary.
    Ping,
    PlayCards { indices: Vec<usize> },
    Yield,
    DiscardCards { indices: Vec<usize> },
    ChooseNextPlayer { index: usize },
    UseSoloJester,
    Reset,
    NewGame { num_players: u32 },
    SetName { seat: usize, name: String },
    /// Carries no seat: the sender is taken from the socket's authenticated
    /// seat, so a client cannot post as anyone but itself.
    SendChat { text: String },
    /// Take back the sender's last move. Only allowed while the move revealed
    /// nothing and nobody else has acted since (see `record_undo_point`).
    Undo,
}

/// Error body for a failed REST call, so a non-2xx status carries the same
/// kind of explanation `ServerMessage::Error` already gives on the socket -
/// the reason a request was refused, not just that it was.
#[derive(Serialize, Debug)]
struct ApiError {
    message: String,
}

impl ApiError {
    fn new(message: impl Into<String>) -> Self {
        ApiError { message: message.into() }
    }
}

/// (status, body) - the ergonomic axum return shape for a REST error.
type ApiErrorResponse = (axum::http::StatusCode, Json<ApiError>);

fn api_error(status: axum::http::StatusCode, message: impl Into<String>) -> ApiErrorResponse {
    (status, Json(ApiError::new(message)))
}

#[derive(Clone, Serialize)]
#[serde(tag = "type", content = "payload")]
enum ServerMessage {
    State(RoomSnapshot),
    /// Sent only to the connection whose action was rejected — never
    /// broadcast, so a refused action isn't announced to the whole table.
    /// Carries the `Err` string `apply_action` returns; the outer field names
    /// the action that failed, since the client can have several pending.
    Error { action: &'static str, message: String },
}

async fn create_game(
    State(state): State<AppState>,
    Json(payload): Json<CreateGameRequest>,
) -> Result<Json<GameResponse>, ApiErrorResponse> {
    if !(1..=4).contains(&payload.num_players) {
        return Err(api_error(
            axum::http::StatusCode::BAD_REQUEST,
            format!("num_players must be 1-4, got {}", payload.num_players),
        ));
    }

    touch(&state.last_activity);
    let mut id = generate_game_code();
    {
        let rooms = state.rooms.read().unwrap();
        while rooms.contains_key(&id) {
            id = generate_game_code();
        }
    }

    // Already validated above; num_players is known to be 1-4 here.
    let daily_day = payload.daily.then(daily::today);
    let mut game = match &daily_day {
        Some(day) => {
            let deal = daily::seed_for(&state.db, day, payload.num_players).await.map_err(|error| {
                tracing::error!("could not read today's challenge: {error}");
                api_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, "Today's challenge is unavailable right now")
            })?;
            deal.deal()
        }
        None => fresh_game(payload.num_players),
    };
    let mut members = Vec::new();
    if let Some(name) = &payload.player_name {
        if let Some(player) = game.players.first_mut() {
            player.name = name.clone();
        }
    }
    let creator_token = new_token();
    members.push(Member {
        seat: 0,
        name: game.players[0].name.clone(),
        host: true, // the room's creator is its first-ever member
        token: creator_token.clone(),
        joined_seq: 0,
    });

    // The first deal's starter is GameState::new's random pick; remember it so
    // the next deal rotates on from there.
    let starter = game.current_player_index;
    let room = Room {
        id: id.clone(),
        members,
        game,
        chat: Vec::new(),
        live: HashMap::new(),
        last_starter: Some(starter),
        started: Vec::new(),
        push_subs: HashMap::new(),
        undo: Vec::new(),
        profiles: HashMap::new(),
        daily: daily_day,
    };
    state.rooms.write().unwrap().insert(id.clone(), room.clone());
    persist_room(&state.db, &room).await;
    record_deal(&state.db, &id, &room.game).await;

    let (tx, _) = broadcast::channel(100);
    state.broadcasts.write().unwrap().insert(id.clone(), tx);

    // Seat 0 is the creator's, assigned here rather than claimed by them.
    Ok(Json(GameResponse {
        id,
        state: redact_for(&snapshot(&room), Some(0)),
        token: creator_token,
    }))
}

#[derive(Serialize, Deserialize)]
struct JoinRequest {
    name: Option<String>,
}

#[derive(Serialize, Debug)]
struct JoinResponse {
    seat_index: usize,
    /// The member's token. Server-side only, like `GameResponse::token`.
    #[serde(skip_serializing)]
    token: String,
    /// True when all player seats were taken and this member got a spectator
    /// seat (they can watch but not act).
    spectator: bool,
}

async fn join_game_seat(
    Path(id): Path<String>,
    State(state): State<AppState>,
    Json(payload): Json<JoinRequest>,
) -> Result<Json<JoinResponse>, ApiErrorResponse> {
    let response = {
        let mut rooms = state.rooms.write().unwrap();
        let room = rooms.get_mut(&id).ok_or_else(|| {
            api_error(
                axum::http::StatusCode::NOT_FOUND,
                format!("No game with code {id}"),
            )
        })?;
        let (seat, is_player, token) = claim_seat(room, payload.name);
        let response = JoinResponse {
            seat_index: seat,
            token,
            spectator: !is_player,
        };
        (response, room.clone())
    };

    persist_room(&state.db, &response.1).await;
    // Everyone already at the table learns the new player's name and seat now,
    // not at the next move: a join used to reach only the database, so each
    // player's roster showed "P2", "P3"... for anyone who joined after them.
    broadcast_room(&state, &response.1);
    touch(&state.last_activity);
    Ok(Json(response.0))
}

/// Sends the room as it is now to every open connection in it.
///
/// Unredacted on purpose: one snapshot goes onto the channel and each
/// connection's send task narrows it to the seat it holds. Redacting here
/// would flatten everyone's view to a single seat's.
fn broadcast_room(state: &AppState, room: &Room) {
    if let Some(tx) = state.broadcasts.read().unwrap().get(&room.id) {
        // Err only means nobody is connected right now - harmless, since a
        // connection is sent the room as soon as it opens.
        let _ = tx.send(ServerMessage::State(snapshot(room)));
    }
}

/// The room, as the caller may see it. A browser whose profile holds a seat
/// gets that seat's view, with `you` set - which is how a returning player
/// learns they're already seated and skips the join. Anyone else gets the
/// everyone-can-see view.
async fn get_game(
    Path(id): Path<String>,
    State(state): State<AppState>,
    jar: CookieJar,
) -> Result<Json<RoomSnapshot>, ApiErrorResponse> {
    let member = member_token_for(&state, &id, None, &jar).await;
    let rooms = state.rooms.read().unwrap();
    if let Some(room) = rooms.get(&id) {
        touch(&state.last_activity);
        Ok(Json(redact_for(&snapshot(room), seat_for_token(room, member.as_deref()))))
    } else {
        Err(api_error(
            axum::http::StatusCode::NOT_FOUND,
            format!("No game with code {id}"),
        ))
    }
}

#[derive(Serialize, Debug)]
struct PushKeyResponse {
    /// The VAPID public key, base64url - `applicationServerKey` for
    /// `pushManager.subscribe`.
    key: String,
}

/// The key browsers subscribe against, or 404 when push isn't configured (the
/// client then stays with page-only notifications).
async fn push_key(State(state): State<AppState>) -> Result<Json<PushKeyResponse>, ApiErrorResponse> {
    match &state.push {
        Some(vapid) => Ok(Json(PushKeyResponse { key: vapid.public_key.clone() })),
        None => Err(api_error(
            axum::http::StatusCode::NOT_FOUND,
            "Push notifications are not configured on this server",
        )),
    }
}

#[derive(Deserialize)]
struct PushSubscribeRequest {
    /// A seat token saved by an older page. Current pages send none: the
    /// profile cookie says who is subscribing.
    #[serde(default)]
    token: Option<String>,
    /// The browser's subscription, or `null` to stop pushes.
    subscription: Option<push::PushSubscription>,
}

/// Stores (or clears) the calling member's push subscription for this room.
///
/// A plain request rather than a socket `GameAction` on purpose: actions are
/// recorded in `game_history` and broadcast to the table, and a subscription
/// endpoint is a capability URL that belongs to neither.
async fn set_push_subscription(
    Path(id): Path<String>,
    State(state): State<AppState>,
    jar: CookieJar,
    Json(payload): Json<PushSubscribeRequest>,
) -> Result<axum::http::StatusCode, ApiErrorResponse> {
    if !state.rooms.read().unwrap().contains_key(&id) {
        return Err(api_error(axum::http::StatusCode::NOT_FOUND, format!("No game with code {id}")));
    }
    let Some(token) = member_token_for(&state, &id, payload.token.as_deref(), &jar).await else {
        return Err(api_error(axum::http::StatusCode::FORBIDDEN, "You don't hold a seat in this room"));
    };
    let room = {
        let mut rooms = state.rooms.write().unwrap();
        let room = rooms.get_mut(&id).ok_or_else(|| {
            api_error(axum::http::StatusCode::NOT_FOUND, format!("No game with code {id}"))
        })?;
        match payload.subscription {
            Some(sub) => {
                push::validate(&sub).map_err(|e| api_error(axum::http::StatusCode::BAD_REQUEST, e))?;
                room.push_subs.insert(token, sub);
            }
            None => {
                room.push_subs.remove(&token);
            }
        }
        room.clone()
    };
    persist_room(&state.db, &room).await;
    touch(&state.last_activity);
    Ok(axum::http::StatusCode::NO_CONTENT)
}

/// Who, if anyone, a just-applied action should push "your turn" to.
///
/// `before` is `(seed, current_player_index)` from just before the action, so
/// both a turn passing and a new deal count as the turn arriving. Only a
/// member with *no open connection* is pushed: a visible page, or a desktop tab
/// in the background, still has its socket and is covered by the chime and the
/// page's own notification. iOS closes a suspended page's socket, which is
/// exactly the case push exists for - and pushing to a player who has the page
/// open would risk iOS revoking the subscription, since every push must show a
/// notification there.
fn turn_push_target(before: (u64, usize), room: &Room) -> Option<(String, push::PushSubscription)> {
    let game = &room.game;
    if game.status != GameStatus::InProgress || game.players.len() < 2 {
        return None; // solo hands the turn straight back; nothing to announce
    }
    if (game.seed, game.current_player_index) == before {
        return None;
    }
    let member = room.members.iter().find(|m| m.seat == game.current_player_index)?;
    if member.token.is_empty() || room.is_live(member) {
        return None;
    }
    let sub = room.push_subs.get(&member.token)?;
    Some((member.token.clone(), sub.clone()))
}

/// Sends the turn push, dropping the subscription if the push service says
/// it's gone. Runs detached so a slow push service never holds up the table.
async fn send_turn_push(state: AppState, vapid: Arc<push::Vapid>, room_id: String, token: String, sub: push::PushSubscription) {
    let payload = serde_json::json!({
        "title": "King Killer - it's your turn",
        "body": format!("Room {room_id}: the table is waiting on you."),
        // Same tag as the page-only notification, so the two never stack.
        "tag": "king-killer-turn",
        "url": format!("/?game={room_id}"),
    })
    .to_string();
    match vapid.send(&sub, payload.as_bytes()).await {
        push::Delivery::Sent => {}
        push::Delivery::Gone => {
            let room = {
                let mut rooms = state.rooms.write().unwrap();
                rooms.get_mut(&room_id).and_then(|room| {
                    // Only if it wasn't replaced by a fresh subscription meanwhile.
                    (room.push_subs.get(&token) == Some(&sub)).then(|| {
                        room.push_subs.remove(&token);
                        room.clone()
                    })
                })
            };
            if let Some(room) = room {
                persist_room(&state.db, &room).await;
            }
        }
        push::Delivery::Failed(reason) => tracing::warn!(room_id = %room_id, "turn push failed: {reason}"),
    }
}

#[derive(Deserialize)]
struct WsParams {
    /// The seat secret issued by `join`/`create`.
    ///
    /// The seat itself is *derived* from this rather than sent alongside it:
    /// a seat number is public, so anything the client asserts about which
    /// seat it holds is worthless. An absent or unrecognised token connects
    /// as nobody - able to watch, refused every action.
    token: Option<String>,
}

/// Whether a frame should be applied to the room at all.
///
/// Identity comes from the socket's authenticated `seat`, never from anything
/// in the message body — a client may not nominate who it is acting as.
/// Everything this rejects is dropped before being timestamped, persisted or
/// broadcast, so a refused frame leaves no trace at all.
///
/// Pure so it can be tested without standing up a WebSocket.
fn should_apply(action: &GameAction, seat: Option<usize>, room: Option<&Room>) -> bool {
    match action {
        // A keepalive is not an action: no state change, no history, no
        // broadcast. Rejecting it here keeps the caller to a single check.
        GameAction::Ping => false,
        // Only the room's host may start a new deal - otherwise a spectator or
        // any later-joining player could reset the table mid-game.
        GameAction::NewGame { .. } | GameAction::Reset => seat.is_some_and(|s| {
            room.is_some_and(|r| r.members.iter().any(|m| m.seat == s && m.host))
        }),
        // You may only rename the seat you connected as.
        GameAction::SetName { seat: requested, .. } => seat == Some(*requested),
        // Turn actions belong to whoever's turn it is. The rules engine already
        // enforces that a turn action resolves against `current_player_index`,
        // so nobody could act *out of turn* - but without this check any
        // connected client could take the current player's turn *for* them,
        // playing their cards or yielding on their behalf.
        GameAction::PlayCards { .. }
        | GameAction::Yield
        | GameAction::DiscardCards { .. }
        | GameAction::ChooseNextPlayer { .. }
        | GameAction::UseSoloJester => seat
            .is_some_and(|s| room.is_some_and(|r| r.game.current_player_index == s)),
        // Anyone seated in the room may chat, spectators included. The sender is
        // taken from the socket seat in apply_action, so there is nothing to
        // spoof; a seatless connection is refused here so it can't cause a
        // pointless history row, persist and broadcast for a message that
        // apply_action would then drop.
        GameAction::SendChat { .. } => seat.is_some(),
        // Only the player who made the move being undone. Not tied to whose
        // turn it is: after a discard the turn has already passed on, and the
        // player who discarded can still take it back until the next one acts.
        GameAction::Undo => seat.is_some_and(|s| {
            room.is_some_and(|r| r.undo.last().is_some_and(|point| point.seat == s))
        }),
        // Deliberately no catch-all: a new action must state its own
        // authorization rather than defaulting to "allowed".
    }
}

/// Label stored in `game_history.action_type`.
fn action_type(action: &GameAction) -> &'static str {
    match action {
        GameAction::Ping => "ping",
        GameAction::PlayCards { .. } => "play_cards",
        GameAction::Yield => "yield",
        GameAction::DiscardCards { .. } => "discard_cards",
        GameAction::ChooseNextPlayer { .. } => "choose_next_player",
        GameAction::UseSoloJester => "use_solo_jester",
        GameAction::Reset => "reset",
        GameAction::NewGame { .. } => "new_game",
        GameAction::SetName { .. } => "set_name",
        GameAction::SendChat { .. } => "send_chat",
        GameAction::Undo => "undo",
    }
}

/// Applies an already-authorized action to the room.
///
/// `seat` is the socket's authenticated seat, used for actions that act *as*
/// the caller. The `Result` is currently discarded by the caller, but it is
/// returned rather than swallowed here so the planned `ServerMessage::Error`
/// has something to report.
fn apply_action(room: &mut Room, action: &GameAction, seat: Option<usize>) -> Result<(), String> {
    match action {
        GameAction::PlayCards { indices } => apply_turn(room, seat, |g| g.play_cards(indices.clone())),
        GameAction::Yield => apply_turn(room, seat, |g| g.yield_turn()),
        GameAction::DiscardCards { indices } => apply_turn(room, seat, |g| g.discard_cards(indices.clone())),
        GameAction::ChooseNextPlayer { index } => apply_turn(room, seat, |g| g.choose_next_player(*index)),
        GameAction::UseSoloJester => apply_turn(room, seat, |g| g.use_solo_jester()),
        GameAction::Undo => undo_last_move(room, seat),
        GameAction::Reset => {
            deal_new_game(room, room.game.players.len() as u32);
            Ok(())
        }
        GameAction::NewGame { num_players } => {
            deal_new_game(room, *num_players);
            Ok(())
        }
        GameAction::SetName { seat, name } => {
            if let Some(player) = room.game.players.get_mut(*seat) {
                player.name = name.clone();
            }
            if let Some(member) = room.members.iter_mut().find(|m| m.seat == *seat) {
                member.name = name.clone();
            }
            // Chat names follow the author, so a rename shows on their past
            // messages too. `message.seat` tracks the author across re-deals
            // (see reassign_seats), so it identifies them reliably.
            for message in room.chat.iter_mut().filter(|m| m.seat == *seat) {
                message.name = name.clone();
            }
            Ok(())
        }
        GameAction::SendChat { text } => {
            // Sender comes from the socket, never the body. A connection with
            // no seat cannot post.
            if let Some(sender_seat) = seat {
                room.push_chat(sender_seat, text);
            }
            Ok(())
        }
        // Rejected by should_apply before reaching here; the arm keeps the
        // match total so adding a variant can't silently break the build.
        GameAction::Ping => Ok(()),
    }
}

/// Runs a turn action and, if it stands, keeps the undo stack in step with it.
fn apply_turn(
    room: &mut Room,
    seat: Option<usize>,
    act: impl FnOnce(&mut GameState) -> Result<(), String>,
) -> Result<(), String> {
    let before = room.game.clone();
    act(&mut room.game)?;
    record_undo_point(room, seat, before);
    Ok(())
}

/// Updates `room.undo` after `seat` made a move from `before`.
///
/// * A move by anyone else ends the previous player's chance to undo - they
///   may only take a move back until the next player acts.
/// * A move that revealed something (see `GameState::is_undoable_from`)
///   clears the stack: going back past it would hide cards again, so
///   nothing before it can be undone either.
/// * Otherwise `before` is pushed, keeping the newest [`UNDO_DEPTH`].
fn record_undo_point(room: &mut Room, seat: Option<usize>, before: GameState) {
    let Some(seat) = seat else {
        room.undo.clear();
        return;
    };
    if room.undo.last().is_some_and(|point| point.seat != seat) {
        room.undo.clear();
    }
    if room.game.is_undoable_from(&before) {
        room.undo.push(UndoPoint { seat, game: before });
        if room.undo.len() > UNDO_DEPTH {
            room.undo.remove(0);
        }
    } else {
        room.undo.clear();
    }
}

/// Restores the state from before `seat`'s last move.
///
/// The whole state comes back, RNG included, so making the same move again
/// plays out exactly as it did. Player names are the exception: a rename
/// since then isn't part of the move. The undo itself is logged so the table
/// sees what happened, and `game_history` records it as an `undo` row - a
/// replay has to keep the same stack to know what that row restores.
fn undo_last_move(room: &mut Room, seat: Option<usize>) -> Result<(), String> {
    let Some(seat) = seat else {
        return Err("Nothing to undo".to_string());
    };
    if !room.undo.last().is_some_and(|point| point.seat == seat) {
        return Err("Nothing to undo".to_string());
    }
    let Some(point) = room.undo.pop() else {
        return Err("Nothing to undo".to_string());
    };
    let names: Vec<String> = room.game.players.iter().map(|p| p.name.clone()).collect();
    room.game = point.game;
    for (player, name) in room.game.players.iter_mut().zip(names) {
        player.name = name;
    }
    room.game.log_undo(seat);
    Ok(())
}

/// The largest WebSocket message the server reads.
const WS_MAX_MESSAGE_BYTES: usize = 16 * 1024;

async fn ws_handler(
    ws: WebSocketUpgrade,
    Path(id): Path<String>,
    Query(params): Query<WsParams>,
    State(state): State<AppState>,
    jar: CookieJar,
) -> impl IntoResponse {
    // Every action is a few hundred bytes and chat stops at 300 characters, so
    // nothing legitimate comes near this; the library's default is 64 MiB
    // (Standards 1.8).
    ws.max_message_size(WS_MAX_MESSAGE_BYTES)
        .max_frame_size(WS_MAX_MESSAGE_BYTES)
        .on_upgrade(move |socket| handle_socket(socket, id, params.token, jar, state))
}

/// Counts one open connection toward its member's `Room::live` for as long as
/// it exists. Dropping it (however `handle_socket` ends) takes the count back.
struct LiveGuard {
    rooms: Arc<RwLock<HashMap<String, Room>>>,
    room_id: String,
    token: String,
}

impl LiveGuard {
    fn new(rooms: &Arc<RwLock<HashMap<String, Room>>>, room_id: &str, token: &str) -> Self {
        if let Some(room) = rooms.write().unwrap().get_mut(room_id) {
            *room.live.entry(token.to_string()).or_insert(0) += 1;
        }
        LiveGuard { rooms: rooms.clone(), room_id: room_id.to_string(), token: token.to_string() }
    }
}

impl Drop for LiveGuard {
    fn drop(&mut self) {
        // A poisoned lock means the server is already failing; don't panic
        // again inside a destructor.
        let Ok(mut rooms) = self.rooms.write() else { return };
        if let Some(room) = rooms.get_mut(&self.room_id) {
            if let Some(n) = room.live.get_mut(&self.token) {
                *n = n.saturating_sub(1);
                if *n == 0 {
                    room.live.remove(&self.token);
                }
            }
        }
    }
}

/// The seat `token` holds in room `id` right now.
///
/// Identity is the token; the seat is only where that person currently sits,
/// and a re-deal moves it (`reassign_seats`). So a connection must look its
/// seat up each time it uses it - never cache the one it had when it opened.
fn current_seat(rooms: &HashMap<String, Room>, id: &str, token: Option<&str>) -> Option<usize> {
    rooms.get(id).and_then(|room| seat_for_token(room, token))
}

async fn handle_socket(socket: WebSocket, id: String, legacy_token: Option<String>, jar: CookieJar, state: AppState) {
    // Who this connection is: the member the profile cookie holds in this room
    // (or an old page's saved token, which also links that member to the
    // cookie). Resolved once - the member, not the seat: everything below
    // looks the seat up from this token each time, since a re-deal moves seats.
    let token = member_token_for(&state, &id, legacy_token.as_deref(), &jar).await;
    // The seat as the connection opens: used for membership (LiveGuard) and
    // the first snapshot.
    let seat = current_seat(&state.rooms.read().unwrap(), &id, token.as_deref());
    // Held until this function returns, i.e. for the life of the connection.
    // Only an authenticated member counts; an observer isn't anyone to seat.
    let _live = seat.and(token.as_deref()).map(|t| LiveGuard::new(&state.rooms, &id, t));
    touch(&state.last_activity);
    let rx = {
        let broadcasts = state.broadcasts.read().unwrap();
        if let Some(tx) = broadcasts.get(&id) {
            tx.subscribe()
        } else {
            return;
        }
    };

    let (mut sender, mut receiver) = socket.split();

    // Errors are this connection's alone, so they need a path the shared
    // broadcast channel can't provide - it fans one message out to every seat,
    // and a rejection announced to the whole table would out a bad guess, a
    // stale click, or a lost race to everyone else at it.
    let (err_tx, mut err_rx) = mpsc::unbounded_channel::<ServerMessage>();

    // Push the current room immediately so a newly-connected client renders.
    let initial = {
        let rooms = state.rooms.read().unwrap();
        rooms.get(&id).map(snapshot)
    };
    if let Some(snap) = initial {
        let msg = serde_json::to_string(&ServerMessage::State(redact_for(&snap, seat))).unwrap();
        if sender.send(Message::Text(msg.into())).await.is_err() {
            return;
        }
    }

    let mut rx = rx;
    let state_send = state.clone();
    let (id_send, token_send) = (id.clone(), token.clone());
    let mut send_task = tokio::spawn(async move {
        loop {
            // A private error and a room update can arrive at the same instant
            // (a rejected action still triggers no broadcast, but an unrelated
            // action from another player might land right after); select! picks
            // whichever is ready without starving the other.
            let outgoing = tokio::select! {
                biased;
                Some(err) = err_rx.recv() => Some(err),
                room_state = rx.recv() => match room_state {
                    Ok(ServerMessage::State(snap)) => {
                        // The channel carries one unredacted snapshot; each
                        // connection narrows it to the seat it holds *now*,
                        // which a re-deal may just have changed.
                        let seat_now = current_seat(&state_send.rooms.read().unwrap(), &id_send, token_send.as_deref());
                        Some(ServerMessage::State(redact_for(&snap, seat_now)))
                    }
                    Ok(ServerMessage::Error { .. }) => None, // never broadcast; unreachable
                    // Fell behind and missed some updates - not fatal. The very
                    // next State message carries the room's current shape in
                    // full, so recovery is automatic; only Closed ends the
                    // connection. A pattern of Ok(_)/Err(Lagged)/else here
                    // previously broke the socket on this, since neither branch
                    // matched and it fell to the else arm below.
                    Err(broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(broadcast::error::RecvError::Closed) => None,
                },
                else => None,
            };
            let Some(outgoing) = outgoing else { break };
            let msg = serde_json::to_string(&outgoing).unwrap();
            if sender.send(Message::Text(msg.into())).await.is_err() {
                break;
            }
        }
    });

    let state_recv = state.clone();
    let recv_err_tx = err_tx.clone();
    let mut recv_task = tokio::spawn(async move {
        let err_tx = recv_err_tx;
        while let Some(Ok(Message::Text(text))) = receiver.next().await {
            if let Ok(action) = serde_json::from_str::<GameAction>(&text) {
                let type_label = action_type(&action);

                // Resolve the seat, authorize and apply under one lock: with
                // separate read-then-write locks a re-deal could land in
                // between and the action would run as a seat that was
                // checked against the old table. Authorization and dispatch
                // both live in pure functions above, so this is only locking.
                let (room, result, before) = {
                    let mut rooms = state_recv.rooms.write().unwrap();
                    let Some(room) = rooms.get_mut(&id) else { continue };
                    let seat = seat_for_token(room, token.as_deref());
                    if !should_apply(&action, seat, Some(room)) {
                        // Distinct from a rejection inside apply_action: this is
                        // a permission the player was never going to have
                        // (someone else's turn, a non-host trying to redeal),
                        // not a mistake in a legal attempt, so it's left silent
                        // rather than narrating what the UI already hides or
                        // disables.
                        continue;
                    }
                    // Whose turn it was, so a turn arriving can be told apart
                    // from one that didn't move (see turn_push_target).
                    let before = (room.game.seed, room.game.current_player_index);
                    // Whether the game was still running, so a finish is
                    // recorded on the action that caused it and only then.
                    let was_running = room.game.status == GameStatus::InProgress;
                    let result = apply_action(room, &action, seat);
                    (Some(room.clone()), result, (before, was_running))
                };
                let (before, was_running) = before;

                if let Err(message) = result {
                    // The player attempted something legal-looking that the
                    // rules engine refused - e.g. a combo that isn't valid, an
                    // insufficient discard. Reported only to them: broadcasting
                    // it would announce a wrong guess to the whole table.
                    let _ = err_tx.send(ServerMessage::Error { action: type_label, message });
                }

                if let Some(room) = room {
                    record_history(&state_recv.db, &id, type_label, &action, &room.game).await;
                    if matches!(action, GameAction::NewGame { .. } | GameAction::Reset) {
                        record_deal(&state_recv.db, &id, &room.game).await;
                    }
                    persist_room(&state_recv.db, &room).await;
                    sync_profiles(&state_recv.db, &room, &action, token.as_deref(), was_running).await;

                    broadcast_room(&state_recv, &room);
                    touch(&state_recv.last_activity);

                    // The turn reached someone whose page isn't running: push.
                    if let (Some(vapid), Some((token, sub))) = (state_recv.push.clone(), turn_push_target(before, &room)) {
                        tokio::spawn(send_turn_push(state_recv.clone(), vapid, id.clone(), token, sub));
                    }
                }
            }
        }
    });

    tokio::select! {
        _ = (&mut send_task) => recv_task.abort(),
        _ = (&mut recv_task) => send_task.abort(),
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use king_killer_core::{Enemy, LogKind, Suit, TurnPhase};

    // A single-connection in-memory pool keeps the same SQLite database alive
    // for the whole test (each :memory: connection would otherwise be its own DB).
    async fn test_pool() -> SqlitePool {
        SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap()
    }


    #[test]
    fn fresh_deals_are_not_seeded_from_the_clock() {
        // Clock seeds made a moment apart share their top bits; random ones
        // spread across the whole range and never repeat.
        let seeds: std::collections::HashSet<u64> = (0..200).map(|_| fresh_game(2).seed).collect();
        assert_eq!(seeds.len(), 200);
        let top: std::collections::HashSet<u64> = seeds.iter().map(|s| s >> 56).collect();
        assert!(top.len() > 50, "top bytes barely vary: {}", top.len());
    }
    #[tokio::test]
    async fn persist_and_reload_roundtrip() {
        let pool = test_pool().await;
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();

        // A 2-player room with a NAMELESS creator (the resume case), a joiner,
        // a spectator, and an in-progress game must survive a reload unchanged.
        let mut game = GameState::new(2);
        let _ = game.play_cards(vec![game.current_player_index]);
        let room = Room {
            id: "TEST01".to_string(),
            members: vec![
                Member { seat: 0, name: String::new(), host: true, token: "tok0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: "tok1".to_string(), joined_seq: 1 },
                Member { seat: 2, name: "Carl".to_string(), host: false, token: "tok2".to_string(), joined_seq: 2 },
            ],
            game,
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };

        persist_room(&pool, &room).await;

        // Simulate a server restart: everything must be reconstructed from the DB.
        let loaded = load_rooms(&pool).await;
        let from_db = loaded.get("TEST01").expect("room must be loaded");
        // Members (including spectators) persist across a restart...
        assert_eq!(
            serde_json::to_string(&room.members).unwrap(),
            serde_json::to_string(&from_db.members).unwrap()
        );
        // ...along with the game state.
        assert_eq!(
            serde_json::to_string(&room.game).unwrap(),
            serde_json::to_string(&from_db.game).unwrap()
        );

        // A later action must also survive a reload unchanged.
        let mut room = room;
        room.game.discard_cards(vec![0]).unwrap_or_default();
        persist_room(&pool, &room).await;
        let loaded = load_rooms(&pool).await;
        assert_eq!(
            serde_json::to_string(&room.game).unwrap(),
            serde_json::to_string(&loaded.get("TEST01").unwrap().game).unwrap()
        );
    }

    #[tokio::test]
    async fn legacy_snapshot_migrates_to_room() {
        let pool = test_pool().await;
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();

        // A pre-room snapshot stores only the GameState JSON plus a seat map.
        let mut game = GameState::new(3);
        game.players[0].name = "Host".to_string();
        let state_json = serde_json::to_string(&game).unwrap();
        let seats = serde_json::to_string(&vec![true, false, true]).unwrap();
        let _ = sqlx::query("INSERT INTO games (id, state_json, occupied_seats) VALUES (?1, ?2, ?3)")
            .bind("LEGACY")
            .bind(&state_json)
            .bind(&seats)
            .execute(&pool)
            .await;

        let loaded = load_rooms(&pool).await;
        let room = loaded.get("LEGACY").expect("legacy room must load");
        // Seat 0 (named) and seat 2 (nameless but claimed) are members; seat 1
        // was never claimed and stays free for a future joiner.
        assert_eq!(room.members.len(), 2);
        assert_eq!(room.members[0].name, "Host");
        assert_eq!(room.members[1].seat, 2);
    }

    #[tokio::test]
    async fn an_unreadable_row_is_skipped_without_taking_the_others_with_it() {
        let pool = test_pool().await;
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();

        // One row that is neither a Room nor a legacy GameState.
        let _ = sqlx::query("INSERT INTO games (id, state_json, occupied_seats) VALUES (?1, ?2, ?3)")
            .bind("BROKEN")
            .bind("{\"not\":\"a room\"}")
            .bind("[]")
            .execute(&pool)
            .await;

        // ...alongside a perfectly good one.
        let good = Room {
            id: "GOOD01".to_string(),
            members: vec![Member { seat: 0, name: "Alice".to_string(), host: true, token: "tok0".to_string(), joined_seq: 0 }],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        persist_room(&pool, &good).await;

        let loaded = load_rooms(&pool).await;
        assert!(loaded.contains_key("GOOD01"), "a bad row must not block good ones");
        assert!(!loaded.contains_key("BROKEN"));
        assert_eq!(loaded.len(), 1);

        // The row is skipped in memory, not deleted: it stays available for
        // inspection rather than being quietly destroyed on startup.
        let (still_there,): (i64,) =
            sqlx::query_as("SELECT COUNT(*) FROM games WHERE id = 'BROKEN'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(still_there, 1);
    }

    #[tokio::test]
    async fn claim_seat_prefers_players_then_spectators() {
        let mut room = Room {
            id: "SEATS".to_string(),
            members: vec![Member { seat: 0, name: "Host".to_string(), host: true, token: "tok0".to_string(), joined_seq: 0 }],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };

        let (bob, bob_player, _) = claim_seat(&mut room, Some("Bob".to_string()));
        assert_eq!(bob, 1);
        assert!(bob_player);

        assert_eq!(room.members.len(), 2);
        assert_eq!(room.game.players[1].name, "Bob");

        // Game is full now: the next joiner watches.
        let (carol, carol_player, _) = claim_seat(&mut room, Some("Carol".to_string()));
        assert_eq!(carol, 2);
        assert!(!carol_player);
        assert_eq!(room.members.len(), 3);
        // Spectators are not game players.
        assert!(room.game.players.iter().all(|p| p.name != "Carol"));
    }

    /// Host, Bob and Carol, in seats 0-2, nobody started yet.
    fn table_of_three(last_starter: Option<usize>) -> Room {
        Room {
            id: "SHUFFLE".to_string(),
            members: vec![
                Member { seat: 0, name: "Host".to_string(), host: true, token: "tok0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: "tok1".to_string(), joined_seq: 1 },
                Member { seat: 2, name: "Carol".to_string(), host: false, token: "tok2".to_string(), joined_seq: 2 },
            ],
            game: GameState::new(3),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        }
    }

    fn name_at(room: &Room, seat: usize) -> String {
        room.members.iter().find(|m| m.seat == seat).map(|m| m.name.clone()).unwrap_or_default()
    }

    fn starter_name(room: &Room) -> String {
        name_at(room, room.game.current_player_index)
    }

    #[tokio::test]
    async fn deal_new_game_keeps_names_and_moves_extra_members_to_watch() {
        let mut room = table_of_three(None);

        // Shrink to two players. Who plays is host-then-recency, so Carol (the
        // latest arrival) plays and Bob watches. Which of the two seats each
        // player gets is shuffled.
        deal_new_game(&mut room, 2);
        assert_eq!(room.game.players.len(), 2);
        let mut playing: Vec<String> = room.game.players.iter().map(|p| p.name.clone()).collect();
        playing.sort();
        assert_eq!(playing, ["Carol", "Host"]);
        for (seat, player) in room.game.players.iter().enumerate() {
            assert_eq!(player.name, name_at(&room, seat), "each seat's player is the member sitting there");
        }
        // Nobody is dropped from the roster; the displaced member watches.
        assert!(room.members.iter().any(|m| m.seat == 2 && m.name == "Bob"));
        assert_eq!(room.members.len(), 3);
    }

    #[tokio::test]
    async fn everyone_starts_once_before_anyone_starts_twice() {
        let mut room = table_of_three(None);
        let mut starters = Vec::new();
        for _ in 0..30 {
            deal_new_game(&mut room, 3);
            starters.push(starter_name(&room));
        }
        for round in starters.chunks(3) {
            let mut round = round.to_vec();
            round.sort();
            assert_eq!(round, ["Bob", "Carol", "Host"], "each round of three deals: {starters:?}");
        }
        assert!(starters.windows(2).all(|w| w[0] != w[1]), "nobody starts twice in a row, even across rounds: {starters:?}");
    }

    #[tokio::test]
    async fn the_seating_changes_between_deals() {
        // Shuffled each deal: over 30 deals of three, seeing the same order
        // every time has odds of (1/6)^29. Seeing fewer than three of the six
        // orders is also vanishingly unlikely.
        let mut room = table_of_three(None);
        let mut orders = HashSet::new();
        for _ in 0..30 {
            deal_new_game(&mut room, 3);
            orders.insert((0..3).map(|seat| name_at(&room, seat)).collect::<Vec<_>>());
        }
        assert!(orders.len() >= 3, "only saw {orders:?}");
    }

    #[tokio::test]
    async fn the_game_that_just_ended_counts_toward_the_round() {
        // Bob (seat 1) started the game being replaced - e.g. the room's first
        // deal, picked by GameState::new - so the next starter is someone else.
        for _ in 0..20 {
            let mut room = table_of_three(Some(1));
            deal_new_game(&mut room, 3);
            assert_ne!(starter_name(&room), "Bob");
            assert_eq!(room.started, ["tok1"]);
        }
    }

    #[tokio::test]
    async fn a_new_round_does_not_start_with_whoever_ended_the_last_one() {
        // Host and Bob have started; Carol (seat 2) started the game just
        // ending, which completes the round. The new round leaves her out.
        for _ in 0..20 {
            let mut room = table_of_three(Some(2));
            room.started = vec!["tok0".to_string(), "tok1".to_string()];
            deal_new_game(&mut room, 3);
            assert_ne!(starter_name(&room), "Carol");
            assert!(room.started.is_empty(), "a fresh round: nobody has started it yet");
        }
    }

    #[tokio::test]
    async fn only_a_filled_seat_starts() {
        // Three seats, one person: the empty seats wait for joiners, and the
        // game must not open on one of them.
        let mut room = table_of_three(None);
        room.members.truncate(1);
        for _ in 0..20 {
            deal_new_game(&mut room, 3);
            assert_eq!(starter_name(&room), "Host");
        }
    }

    #[tokio::test]
    async fn the_starter_is_in_range_when_the_table_shrinks_past_the_last_one() {
        // Carol started from seat 2, and the next deal has two seats.
        let mut room = table_of_three(Some(2));
        deal_new_game(&mut room, 2);
        assert!(room.game.current_player_index < 2);
        assert_eq!(room.last_starter, Some(room.game.current_player_index));
    }

    #[test]
    fn the_same_seed_seats_and_starts_the_same_way() {
        // Seating and the starter are drawn from the deal's seed, so a deal is
        // reproducible from it like the cards are.
        let draw = || {
            let mut room = table_of_three(Some(0));
            let mut rng = GameRng::new(42);
            let previous = credit_last_starter(&mut room);
            reassign_seats(&mut room, 3, &mut rng);
            let starter = pick_starter(&mut room, 3, previous.as_deref(), &mut rng);
            (room.members.iter().map(|m| m.seat).collect::<Vec<_>>(), starter)
        };
        assert_eq!(draw(), draw());
    }

    #[tokio::test]
    async fn creating_a_room_records_who_goes_first() {
        let state = test_state().await;
        let created = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 3, player_name: None, daily: false }))
            .await
            .unwrap()
            .0;
        let room = state.rooms.read().unwrap()[&created.id].clone();
        assert_eq!(room.last_starter, Some(room.game.current_player_index));
    }

    #[tokio::test]
    async fn solo_deals_start_with_the_only_seat() {
        let mut room = table_of_three(None);
        room.members.truncate(1);
        for _ in 0..5 {
            deal_new_game(&mut room, 1);
            assert_eq!(room.game.current_player_index, 0);
        }
    }

    /// A minimal AppState for calling handlers directly, without a router.
    async fn test_state() -> AppState {
        let db = test_pool().await;
        sqlx::migrate!("./migrations").run(&db).await.unwrap();
        AppState {
            rooms: Arc::new(RwLock::new(HashMap::new())),
            broadcasts: Arc::new(RwLock::new(HashMap::new())),
            last_activity: Arc::new(RwLock::new(Instant::now())),
            db,
            push: None,
            limits: Arc::new(limits::Limits::default()),
            reviews: Arc::new(review::Reviews::default()),
        }
    }

    #[tokio::test]
    async fn create_game_rejects_a_bad_player_count_with_a_reason() {
        let state = test_state().await;
        let payload = CreateGameRequest { num_players: 0, player_name: None, daily: false };
        let err = create_game(State(state), Json(payload)).await.unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::BAD_REQUEST);
        assert!(err.1.0.message.contains('0'), "the offending value appears in the message");
    }

    #[tokio::test]
    async fn create_game_rejects_five_players_too() {
        let state = test_state().await;
        let payload = CreateGameRequest { num_players: 5, player_name: None, daily: false };
        let err = create_game(State(state), Json(payload)).await.unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn create_game_succeeds_for_every_valid_player_count() {
        for n in 1..=4u32 {
            let state = test_state().await;
            let payload = CreateGameRequest { num_players: n, player_name: None, daily: false };
            let response = create_game(State(state), Json(payload)).await.unwrap();
            assert_eq!(response.0.state.game.players.len(), n as usize);
        }
    }

    #[tokio::test]
    async fn join_unknown_game_reports_the_code_that_was_not_found() {
        let state = test_state().await;
        let payload = JoinRequest { name: None };
        let err = join_game_seat(Path("NOSUCH".to_string()), State(state), Json(payload))
            .await
            .unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::NOT_FOUND);
        assert!(err.1.0.message.contains("NOSUCH"), "the room code appears in the message");
    }

    #[tokio::test]
    async fn get_unknown_game_reports_the_code_that_was_not_found() {
        let state = test_state().await;
        let err = get_game(Path("GHOST99".to_string()), State(state), CookieJar::default()).await.unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::NOT_FOUND);
        assert!(err.1.0.message.contains("GHOST99"));
    }

    #[tokio::test]
    async fn join_a_real_game_succeeds_and_issues_a_token() {
        let state = test_state().await;
        let create_payload = CreateGameRequest { num_players: 2, player_name: None, daily: false };
        let created = create_game(State(state.clone()), Json(create_payload)).await.unwrap();

        let join_payload = JoinRequest { name: Some("Newcomer".to_string()) };
        let joined = join_game_seat(Path(created.0.id.clone()), State(state), Json(join_payload))
            .await
            .unwrap();
        assert_eq!(joined.0.seat_index, 1);
        assert!(!joined.0.token.is_empty());
    }

    #[tokio::test]
    async fn a_smaller_new_deal_seats_the_host_and_the_most_recent_arrivals() {
        // Four people, re-dealt as a 2-player game. The old behaviour kept
        // whoever held seats 0 and 1 - so an early joiner who had been
        // spectating stayed in while the person who just arrived to play
        // sat out.
        let mut room = Room {
            id: "RECENCY".to_string(),
            members: vec![
                Member { seat: 0, name: "Host".to_string(), host: true, token: "t0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Early".to_string(), host: false, token: "t1".to_string(), joined_seq: 1 },
                Member { seat: 2, name: "Later".to_string(), host: false, token: "t2".to_string(), joined_seq: 2 },
                Member { seat: 3, name: "Newest".to_string(), host: false, token: "t3".to_string(), joined_seq: 3 },
            ],
            game: GameState::new(4),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };

        deal_new_game(&mut room, 2);

        let seat_of = |name: &str| room.members.iter().find(|m| m.name == name).unwrap().seat;
        // Which of the two seats each gets is shuffled.
        assert!(seat_of("Host") < 2, "the host always plays");
        assert!(seat_of("Newest") < 2, "the most recent arrival takes the other seat");
        assert!(seat_of("Later") >= 2, "earlier arrivals move to spectator seats");
        assert!(seat_of("Early") >= 2);
        assert_eq!(room.game.players.len(), 2);
    }

    #[tokio::test]
    async fn a_re_deal_does_not_re_attribute_old_chat_messages() {
        // Chat outlives a deal and records the sender's seat. When seats move,
        // an un-remapped message would be credited to whoever inherited the
        // seat - and the client decides which messages are "yours" by exactly
        // that comparison, so your opponent's old lines would render as yours.
        let mut room = Room {
            id: "CHATSEAT".to_string(),
            members: vec![
                Member { seat: 0, name: "Host".to_string(), host: true, token: "t0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Early".to_string(), host: false, token: "t1".to_string(), joined_seq: 1 },
                Member { seat: 2, name: "Newest".to_string(), host: false, token: "t2".to_string(), joined_seq: 2 },
            ],
            game: GameState::new(3),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        room.push_chat(1, "said by Early");
        room.push_chat(2, "said by Newest");

        deal_new_game(&mut room, 2);

        // Newest moved 2 -> 1 and Early 1 -> 2; each message follows its author.
        let seat_of = |name: &str| room.members.iter().find(|m| m.name == name).unwrap().seat;
        let early = room.chat.iter().find(|m| m.text == "said by Early").unwrap();
        let newest = room.chat.iter().find(|m| m.text == "said by Newest").unwrap();
        assert_eq!(early.seat, seat_of("Early"));
        assert_eq!(newest.seat, seat_of("Newest"));
        assert_ne!(early.seat, newest.seat, "two authors never collapse onto one seat");

        // The displayed name is still the one captured at send time.
        assert_eq!(early.name, "Early");
        assert_eq!(newest.name, "Newest");
    }

    #[tokio::test]
    async fn reassigning_seats_keeps_every_token_working() {
        // Seats move; identity doesn't. A player whose seat changed must still
        // authenticate - on their *new* seat.
        let mut room = Room {
            id: "TOKMOVE".to_string(),
            members: vec![
                Member { seat: 0, name: "Host".to_string(), host: true, token: "t0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Early".to_string(), host: false, token: "t1".to_string(), joined_seq: 1 },
                Member { seat: 2, name: "Newest".to_string(), host: false, token: "t2".to_string(), joined_seq: 2 },
            ],
            game: GameState::new(3),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };

        deal_new_game(&mut room, 2);

        // Host and Newest share the two player seats in a shuffled order.
        let host = seat_for_token(&room, Some("t0")).unwrap();
        let newest = seat_for_token(&room, Some("t2")).unwrap();
        let mut players = [host, newest];
        players.sort();
        assert_eq!(players, [0, 1], "Newest moved up and its token follows");
        assert_eq!(seat_for_token(&room, Some("t1")), Some(2), "Early moved down, still authenticates");
        // Every seat is distinct - a duplicate would let two people act as one.
        let mut seats: Vec<usize> = room.members.iter().map(|m| m.seat).collect();
        seats.sort();
        assert_eq!(seats, vec![0, 1, 2]);
    }

    #[tokio::test]
    async fn the_snapshot_tells_each_connection_which_seat_is_theirs() {
        // The client can't work this out itself: MemberView carries no token,
        // and a re-deal can move the seat it was given at join.
        let room = host_room();
        let truth = snapshot(&room);
        assert_eq!(redact_for(&truth, Some(1)).you, Some(1));
        assert_eq!(redact_for(&truth, Some(2)).you, Some(2));
        assert_eq!(redact_for(&truth, None).you, None, "an anonymous reader is nobody");
    }

    #[tokio::test]
    async fn arrival_order_keeps_increasing_as_people_join() {
        let mut room = Room {
            id: "SEQ".to_string(),
            members: vec![],
            game: GameState::new(4),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        for _ in 0..4 {
            claim_seat(&mut room, None);
        }
        let mut seqs: Vec<u64> = room.members.iter().map(|m| m.joined_seq).collect();
        seqs.sort();
        assert_eq!(seqs, vec![0, 1, 2, 3], "each arrival gets a later number");
    }

    #[tokio::test]
    async fn persist_history_records_seed_and_version() {
        let pool = test_pool().await;
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();

        let game = GameState::new(2);
        persist_room(&pool, &Room {
            id: "GAME01".to_string(),
            members: vec![Member { seat: 0, name: String::new(), host: true, token: "tok0".to_string(), joined_seq: 0 }],
            game,
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        })
        .await;
        let game = GameState::new(2);
        record_history(&pool, "GAME01", "yield", &GameAction::Yield, &game).await;

        let (seed, version): (i64, i64) =
            sqlx::query_as("SELECT seed, version FROM game_history")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(seed, game.seed as i64);
        assert_eq!(version, game.version as i64);
    }

    #[tokio::test]
    async fn only_the_first_ever_joiner_is_host() {
        let mut room = Room {
            id: "HOSTTEST".to_string(),
            members: vec![],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };

        let (alice_seat, _, alice_token) = claim_seat(&mut room, Some("Alice".to_string()));
        let alice = room.members.iter().find(|m| m.seat == alice_seat).unwrap();
        assert!(alice.host, "the first-ever member of an empty room is host");
        assert!(!alice_token.is_empty(), "joining issues a seat token");
        assert_eq!(seat_for_token(&room, Some(&alice_token)), Some(alice_seat));

        let (bob_seat, _, _) = claim_seat(&mut room, Some("Bob".to_string()));
        let bob = room.members.iter().find(|m| m.seat == bob_seat).unwrap();
        assert!(!bob.host, "a later joiner is never host, even taking a player seat");

        // Fill the remaining player seats and overflow into spectators: still
        // no one but Alice is ever host.
        let (carol_seat, carol_is_player, _) = claim_seat(&mut room, Some("Carol".to_string()));
        assert!(!carol_is_player, "2-player room: Carol is a spectator");
        let carol = room.members.iter().find(|m| m.seat == carol_seat).unwrap();
        assert!(!carol.host);
    }

    #[tokio::test]
    async fn host_survives_a_new_deal() {
        // Member.host is keyed by seat and deal_new_game never touches
        // `members`, so a new deal must not silently demote or lose the host.
        let mut room = Room {
            id: "HOSTPERSIST".to_string(),
            members: vec![
                Member { seat: 0, name: "Alice".to_string(), host: true, token: "tok0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: "tok1".to_string(), joined_seq: 1 },
            ],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };

        deal_new_game(&mut room, 3);

        let alice = room.members.iter().find(|m| m.name == "Alice").unwrap();
        assert!(alice.host, "the host survives a re-deal");
        assert!(alice.seat < 3, "and still plays");
        assert_eq!(room.members.iter().filter(|m| m.host).count(), 1, "still exactly one host");
    }



    fn host_room() -> Room {
        Room {
            id: "SOCK".to_string(),
            members: vec![
                Member { seat: 0, name: "Alice".to_string(), host: true, token: "tok0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: "tok1".to_string(), joined_seq: 1 },
                Member { seat: 2, name: "Wanda".to_string(), host: false, token: "tok2".to_string(), joined_seq: 2 },
            ],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        }
    }

    // ---- should_apply: the socket's authorization decision ----

    #[test]
    fn a_seat_is_reached_only_by_its_own_token() {
        let room = host_room();
        assert_eq!(seat_for_token(&room, Some("tok0")), Some(0));
        assert_eq!(seat_for_token(&room, Some("tok1")), Some(1));
        assert_eq!(seat_for_token(&room, Some("tok2")), Some(2));
    }

    #[test]
    fn an_absent_empty_or_wrong_token_is_nobody() {
        // A seat number is public, so identity has to rest on something that
        // isn't. Anything unrecognised connects as an observer.
        let room = host_room();
        assert_eq!(seat_for_token(&room, None), None);
        assert_eq!(seat_for_token(&room, Some("")), None, "an empty token matches nothing");
        assert_eq!(seat_for_token(&room, Some("guess")), None);
        assert_eq!(seat_for_token(&room, Some("TOK0")), None, "tokens are compared exactly");
    }

    #[test]
    fn a_room_predating_tokens_authenticates_nobody() {
        // Members recovered from a pre-token snapshot have empty tokens. That
        // must not become a skeleton key that matches an absent token.
        let mut room = host_room();
        for m in room.members.iter_mut() {
            m.token = String::new();
        }
        assert_eq!(seat_for_token(&room, Some("")), None);
        assert_eq!(seat_for_token(&room, None), None);
        assert_eq!(seat_for_token(&room, Some("tok0")), None);
    }

    #[test]
    fn tokens_are_unique_per_seat_and_hard_to_guess() {
        let mut room = Room {
            id: "TOK".to_string(),
            members: vec![],
            game: GameState::new(4),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        let mut issued = Vec::new();
        for name in ["a", "b", "c", "d"] {
            let (_, _, token) = claim_seat(&mut room, Some(name.to_string()));
            assert!(token.len() >= 32, "a guessable token is no token at all");
            assert!(!issued.contains(&token), "every seat gets its own");
            issued.push(token);
        }
    }

    /// A 2-player room as `load_rooms` rebuilds one persisted before seat
    /// tokens: both seats held by members nobody can authenticate as.
    fn legacy_room() -> Room {
        Room {
            id: "LEGACY".to_string(),
            members: vec![
                Member { seat: 0, name: "Alice".to_string(), host: true, token: String::new(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: String::new(), joined_seq: 1 },
            ],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        }
    }

    #[test]
    fn a_joiner_reclaims_a_legacy_seat_instead_of_watching() {
        let mut room = legacy_room();
        let (seat, is_player, token) = claim_seat(&mut room, Some("Carol".to_string()));
        assert!(is_player, "a tokenless seat is reclaimed, not left to block the game");
        assert!(seat < 2);
        assert_eq!(seat_for_token(&room, Some(&token)), Some(seat), "the new token authenticates");
        assert_eq!(room.members.len(), 2, "the legacy member is taken over, not duplicated");
        let member = room.members.iter().find(|m| m.seat == seat).unwrap();
        assert_eq!(member.name, "Carol");
        assert_eq!(room.game.players[seat].name, "Carol");
    }

    #[test]
    fn a_returning_player_reclaims_their_own_legacy_seat_and_host() {
        let mut room = legacy_room();
        // Case and surrounding space differ from the stored name.
        let (seat, is_player, token) = claim_seat(&mut room, Some(" alice ".to_string()));
        assert!(is_player);
        assert_eq!(seat, 0, "the name match wins over the other legacy seat");
        assert!(room.members[0].host, "the host flag carries over, so the room can still re-deal");
        assert_eq!(seat_for_token(&room, Some(&token)), Some(0));
        // Bob's seat is untouched and still unclaimed.
        assert!(room.members[1].token.is_empty());
    }

    #[test]
    fn a_free_seat_is_preferred_over_an_unmatched_legacy_one() {
        let mut room = Room {
            id: "LEGACY3".to_string(),
            members: vec![Member { seat: 0, name: "Alice".to_string(), host: true, token: String::new(), joined_seq: 0 }],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        let (seat, is_player, _) = claim_seat(&mut room, Some("Dave".to_string()));
        assert!(is_player);
        assert_eq!(seat, 1, "Alice may still come back for seat 0");
        assert!(room.members[0].token.is_empty());
        assert_eq!(room.members.len(), 2);
    }

    #[test]
    fn a_reclaimed_seat_counts_as_a_fresh_arrival() {
        let mut room = legacy_room();
        let (seat, _, _) = claim_seat(&mut room, Some("Carol".to_string()));
        let member = room.members.iter().find(|m| m.seat == seat).unwrap();
        assert_eq!(member.joined_seq, 2, "re-deal ordering sees the reclaimer as the newest arrival");
    }

    #[test]
    fn legacy_spectators_are_not_reclaimed_as_player_seats() {
        let mut room = legacy_room();
        room.members[0].token = "tok0".to_string();
        room.members[1].token = "tok1".to_string();
        room.members.push(Member { seat: 2, name: "Wanda".to_string(), host: false, token: String::new(), joined_seq: 2 });
        let (seat, is_player, _) = claim_seat(&mut room, Some("Wanda".to_string()));
        assert!(!is_player, "a full table still turns a joiner into a spectator");
        assert_eq!(seat, 3);
    }

    #[test]
    fn the_snapshot_never_carries_a_token() {
        // RoomSnapshot goes to every client, so a token on it would hand every
        // seat's secret to everyone - the exact opposite of the point.
        let room = host_room();
        let json = serde_json::to_string(&snapshot(&room)).unwrap();
        for m in &room.members {
            assert!(!json.contains(&m.token), "token for seat {} leaked", m.seat);
        }
        assert!(!json.contains("token"), "no token field at all on the wire");
    }

    #[test]
    fn api_error_carries_the_given_message() {
        let (status, Json(body)) = api_error(axum::http::StatusCode::NOT_FOUND, "no such room");
        assert_eq!(status, axum::http::StatusCode::NOT_FOUND);
        assert_eq!(body.message, "no such room");
    }

    #[test]
    fn api_error_accepts_a_formatted_message() {
        let id = "ABC123";
        let (_, Json(body)) = api_error(
            axum::http::StatusCode::NOT_FOUND,
            format!("No game with code {id}"),
        );
        assert_eq!(body.message, "No game with code ABC123");
    }

    #[test]
    fn keepalive_is_never_applied() {
        // Not an action: no state change, no history row, no broadcast.
        let room = host_room();
        assert!(!should_apply(&GameAction::Ping, Some(0), Some(&room)));
    }

    #[test]
    fn only_the_host_may_start_a_new_deal() {
        let room = host_room();
        for action in [GameAction::Reset, GameAction::NewGame { num_players: 3 }] {
            assert!(should_apply(&action, Some(0), Some(&room)), "host may");
            assert!(!should_apply(&action, Some(1), Some(&room)), "a seated non-host may not");
            assert!(!should_apply(&action, Some(2), Some(&room)), "a spectator may not");
            assert!(!should_apply(&action, None, Some(&room)), "a seatless connection may not");
            assert!(!should_apply(&action, Some(0), None), "not for an unknown room");
        }
    }

    #[test]
    fn set_name_may_only_target_the_connected_seat() {
        let room = host_room();
        let rename = |seat: usize| GameAction::SetName { seat, name: "X".to_string() };
        assert!(should_apply(&rename(1), Some(1), Some(&room)));
        assert!(!should_apply(&rename(0), Some(1), Some(&room)), "cannot rename another seat");
        assert!(!should_apply(&rename(0), None, Some(&room)), "a seatless connection renames nobody");
    }

    #[test]
    fn turn_actions_are_restricted_to_whoever_s_turn_it_is() {
        // The rules engine already resolves these against current_player_index,
        // so nobody could act out of turn - but before this gate any connected
        // client could take the current player's turn for them.
        let mut room = host_room();
        room.game.current_player_index = 1; // new() randomises the starting seat

        for action in [
            GameAction::Yield,
            GameAction::PlayCards { indices: vec![0] },
            GameAction::DiscardCards { indices: vec![0] },
            GameAction::ChooseNextPlayer { index: 0 },
            GameAction::UseSoloJester,
        ] {
            assert!(should_apply(&action, Some(1), Some(&room)), "the current player may act");
            assert!(!should_apply(&action, Some(0), Some(&room)), "another seat may not act for them");
            assert!(!should_apply(&action, Some(2), Some(&room)), "a spectator may not act");
            assert!(!should_apply(&action, None, Some(&room)), "a seatless connection may not act");
            assert!(!should_apply(&action, Some(1), None), "not for an unknown room");
        }
    }

    #[test]
    fn the_jester_player_may_choose_any_seat_including_their_own() {
        // After a Jester its player picks who goes next, from any seat - and any
        // includes themselves. should_apply only checks that the chooser is
        // the current player; it does not, and must not, care which index
        // they picked - that legality lives in choose_next_player itself.
        let mut room = host_room();
        room.game.current_player_index = 0; // new() randomises the starting seat
        for target in 0..room.members.len() {
            assert!(
                should_apply(&GameAction::ChooseNextPlayer { index: target }, Some(0), Some(&room)),
                "seat 0 choosing seat {target} (self-choice included) must be allowed through the gate"
            );
        }
    }

    #[test]
    fn the_gate_follows_the_turn_as_it_moves() {
        let mut room = host_room();
        room.game.current_player_index = 0;
        assert!(should_apply(&GameAction::Yield, Some(0), Some(&room)));
        assert!(!should_apply(&GameAction::Yield, Some(1), Some(&room)));

        room.game.current_player_index = 1;
        assert!(!should_apply(&GameAction::Yield, Some(0), Some(&room)));
        assert!(should_apply(&GameAction::Yield, Some(1), Some(&room)));
    }

    fn dealt_room() -> Room {
        let mut room = Room {
            id: "REDACT".to_string(),
            members: vec![
                Member { seat: 0, name: "Alice".to_string(), host: true, token: "tok0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: "tok1".to_string(), joined_seq: 1 },
            ],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        room.push_chat(0, "hello");
        room
    }

    #[test]
    fn a_seat_sees_its_own_hand_and_nobody_else_s() {
        let room = dealt_room();
        let truth = snapshot(&room);
        let view = redact_for(&truth, Some(0));

        assert_eq!(view.game.players[0].hand, truth.game.players[0].hand, "own hand is intact");
        assert_ne!(view.game.players[1].hand, truth.game.players[1].hand, "the other hand is hidden");
        assert_eq!(
            view.game.players[1].hand.len(),
            truth.game.players[1].hand.len(),
            "the count is public - the roster shows it"
        );
        assert!(
            view.game.players[1].hand.iter().all(|c| c.suit.is_none()),
            "no suit survives redaction"
        );
    }

    #[test]
    fn a_spectator_and_an_anonymous_reader_see_no_hands_at_all() {
        let room = dealt_room();
        let truth = snapshot(&room);
        for seat in [Some(5usize), None] {
            let view = redact_for(&truth, seat);
            for (i, p) in view.game.players.iter().enumerate() {
                assert_ne!(p.hand, truth.game.players[i].hand, "seat {i} hidden from {seat:?}");
                assert_eq!(p.hand.len(), truth.game.players[i].hand.len());
            }
        }
    }

    #[test]
    fn the_tavern_order_never_leaves_the_server() {
        let room = dealt_room();
        let truth = snapshot(&room);
        let view = redact_for(&truth, Some(0));
        assert_eq!(view.game.tavern_deck.len(), truth.game.tavern_deck.len(), "count is public");
        assert!(
            view.game.tavern_deck.iter().all(|c| c.suit.is_none()),
            "the order is the next few draws, so none of it is sent"
        );
    }

    #[test]
    fn the_castle_keeps_its_contents_but_loses_its_order() {
        let room = dealt_room();
        let truth = snapshot(&room);
        let view = redact_for(&truth, Some(0));

        let mut expected: Vec<u32> = truth.game.castle_deck.iter().map(|c| c.id).collect();
        let actual: Vec<u32> = view.game.castle_deck.iter().map(|c| c.id).collect();
        expected.sort();
        assert_eq!(actual, expected, "same enemies, canonical order - the UI sorts them itself");
        assert!(actual.windows(2).all(|w| w[0] <= w[1]), "order reveals nothing about the shuffle");
    }

    #[test]
    fn the_discard_pile_keeps_only_its_count() {
        // What's left after a Hearts heal would say which cards went under the
        // Tavern - and with the heal undoable, that would be a free peek.
        let mut room = dealt_room();
        room.game.discard_pile = vec![
            Card::new(Suit::Hearts, Rank::Number(4), 7001),
            Card::new(Suit::Clubs, Rank::Number(8), 7004),
        ];
        let view = redact_for(&snapshot(&room), Some(0));
        assert_eq!(view.game.discard_pile.len(), 2);
        assert!(view.game.discard_pile.iter().all(|c| c.suit.is_none() && c.id > u32::MAX - 1000));
    }

    #[test]
    fn public_information_is_left_alone() {
        let mut room = dealt_room();
        room.game.played_cards = vec![Card::new(Suit::Spades, Rank::Number(9), 7002)];
        room.game.last_played = Some(vec![Card::new(Suit::Clubs, Rank::Ace, 7003)]);
        let truth = snapshot(&room);
        let view = redact_for(&truth, Some(1));

        assert_eq!(view.game.played_cards, truth.game.played_cards);
        assert_eq!(view.game.last_played, truth.game.last_played);
        assert_eq!(view.game.active_enemy, truth.game.active_enemy);
        assert_eq!(view.chat.len(), truth.chat.len());
        assert_eq!(view.members, truth.members);
    }

    #[test]
    fn redaction_is_byte_stable_for_the_same_state() {
        // The client diffs snapshot JSON to decide whether anything moved, so
        // placeholder ids must not churn between frames.
        let room = dealt_room();
        let truth = snapshot(&room);
        let a = serde_json::to_string(&redact_for(&truth, Some(0))).unwrap();
        let b = serde_json::to_string(&redact_for(&truth, Some(0))).unwrap();
        assert_eq!(a, b);
    }

    #[test]
    fn anyone_seated_may_chat_including_spectators() {
        let room = host_room();
        let msg = GameAction::SendChat { text: "hi".into() };
        assert!(should_apply(&msg, Some(0), Some(&room)));
        assert!(should_apply(&msg, Some(2), Some(&room)), "watching is not a reason to be silent");
        assert!(
            !should_apply(&msg, None, Some(&room)),
            "a seatless connection is refused here so it cannot cause a pointless persist and broadcast"
        );
    }

    // ---- action_type: the label written to game_history ----

    #[test]
    fn every_action_has_a_stable_history_label() {
        let cases = [
            (GameAction::Ping, "ping"),
            (GameAction::PlayCards { indices: vec![] }, "play_cards"),
            (GameAction::Yield, "yield"),
            (GameAction::DiscardCards { indices: vec![] }, "discard_cards"),
            (GameAction::ChooseNextPlayer { index: 0 }, "choose_next_player"),
            (GameAction::UseSoloJester, "use_solo_jester"),
            (GameAction::Reset, "reset"),
            (GameAction::NewGame { num_players: 2 }, "new_game"),
            (GameAction::SetName { seat: 0, name: String::new() }, "set_name"),
            (GameAction::SendChat { text: String::new() }, "send_chat"),
        ];
        for (action, expected) in cases {
            assert_eq!(action_type(&action), expected);
        }
    }

    // ---- apply_action: dispatch ----

    #[test]
    fn set_name_updates_both_the_player_and_the_member() {
        // Two records carry a name; updating only one leaves the roster and the
        // board disagreeing about who you are.
        let mut room = host_room();
        apply_action(&mut room, &GameAction::SetName { seat: 1, name: "Robert".into() }, Some(1)).unwrap();
        assert_eq!(room.members.iter().find(|m| m.seat == 1).unwrap().name, "Robert");
        assert_eq!(room.game.players[1].name, "Robert");
    }

    #[test]
    fn chat_is_attributed_to_the_socket_seat_not_the_payload() {
        let mut room = host_room();
        apply_action(&mut room, &GameAction::SendChat { text: "hello".into() }, Some(1)).unwrap();
        assert_eq!(room.chat.len(), 1);
        assert_eq!(room.chat[0].seat, 1, "the sender is the connection, not anything sent");
        assert_eq!(room.chat[0].name, "Bob");
    }

    #[test]
    fn a_seatless_connection_cannot_chat() {
        let mut room = host_room();
        apply_action(&mut room, &GameAction::SendChat { text: "hello".into() }, None).unwrap();
        assert!(room.chat.is_empty());
    }

    #[test]
    fn new_game_redeals_at_the_requested_size_and_keeps_the_host() {
        let mut room = host_room();
        apply_action(&mut room, &GameAction::NewGame { num_players: 3 }, Some(0)).unwrap();
        assert_eq!(room.game.players.len(), 3);
        assert_eq!(room.members.iter().filter(|m| m.host).count(), 1);
        assert!(room.members.iter().find(|m| m.host).unwrap().seat < 3, "the host plays, in whichever seat");
    }

    #[test]
    fn an_illegal_play_reports_an_error_and_leaves_the_game_alone() {
        // apply_action's Result reaches the player as ServerMessage::Error,
        // sent privately rather than broadcast (see should_apply's caller in
        // handle_socket).
        let mut room = host_room();
        let before = room.game.players[room.game.current_player_index].hand.clone();
        let err = apply_action(&mut room, &GameAction::PlayCards { indices: vec![99] }, Some(0));
        assert!(err.is_err(), "an out-of-range index is rejected");
        assert_eq!(room.game.players[room.game.current_player_index].hand, before);
    }


    fn chat_room() -> Room {
        Room {
            id: "CHAT".to_string(),
            members: vec![
                Member { seat: 0, name: "Alice".to_string(), host: true, token: "tok0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: "tok1".to_string(), joined_seq: 1 },
                Member { seat: 2, name: "Wanda".to_string(), host: false, token: "tok2".to_string(), joined_seq: 2 }, // spectator
            ],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        }
    }

    #[test]
    fn chat_is_attributed_to_the_sending_seat() {
        let mut room = chat_room();
        room.push_chat(1, "hello");
        assert_eq!(room.chat.len(), 1);
        assert_eq!(room.chat[0].seat, 1);
        assert_eq!(room.chat[0].name, "Bob");
        assert_eq!(room.chat[0].text, "hello");
    }

    #[test]
    fn spectators_can_chat() {
        // Watching a game and being unable to say anything would make the
        // feature useless for exactly the people most likely to use it.
        let mut room = chat_room();
        room.push_chat(2, "nice play");
        assert_eq!(room.chat.len(), 1);
        assert_eq!(room.chat[0].name, "Wanda");
    }

    #[test]
    fn a_seat_outside_the_roster_cannot_post() {
        // `seat` arrives from a query param, so an arbitrary value must not be
        // able to inject messages.
        let mut room = chat_room();
        room.push_chat(99, "i am nobody");
        assert!(room.chat.is_empty());
    }

    #[test]
    fn blank_messages_are_dropped_and_text_is_trimmed() {
        let mut room = chat_room();
        room.push_chat(0, "   ");
        room.push_chat(0, "\n\t");
        assert!(room.chat.is_empty(), "whitespace-only messages are not stored");

        room.push_chat(0, "  padded  ");
        assert_eq!(room.chat[0].text, "padded");
    }

    #[test]
    fn long_multibyte_messages_are_truncated_without_panicking() {
        // Byte-slicing at CHAT_MAX_LEN would panic here: these are 4-byte
        // characters, so the boundary lands mid-codepoint.
        let mut room = chat_room();
        let long_emoji = "🂡".repeat(CHAT_MAX_LEN + 50);
        room.push_chat(0, &long_emoji);
        assert_eq!(room.chat[0].text.chars().count(), CHAT_MAX_LEN);
    }

    #[test]
    fn chat_history_is_capped() {
        let mut room = chat_room();
        for i in 0..(CHAT_CAP + 25) {
            room.push_chat(0, &format!("msg {}", i));
        }
        assert_eq!(room.chat.len(), CHAT_CAP);
        // The newest survive, the oldest fall off the front.
        assert_eq!(room.chat.last().unwrap().text, format!("msg {}", CHAT_CAP + 24));
    }

    #[test]
    fn a_rename_is_reflected_across_the_chat_log() {
        let mut room = chat_room();
        room.push_chat(1, "before");
        room.push_chat(0, "from alice");
        apply_action(&mut room, &GameAction::SetName { seat: 1, name: "Robert".into() }, Some(1)).unwrap();
        room.push_chat(1, "after");
        assert_eq!(room.chat[0].name, "Robert", "past messages take the new name");
        assert_eq!(room.chat[1].name, "Alice", "other seats are untouched");
        assert_eq!(room.chat[2].name, "Robert");
    }

    // ---- HTTP: the real router, not just the handler functions ----
    //
    // The tests above call handlers directly, which skips routing, body
    // extraction and the status line a client actually sees. These go through
    // `api_router` with tower's `oneshot`, so no port is needed.

    use axum::body::Body;
    use axum::http::{Request, StatusCode};
    use tower::ServiceExt;

    async fn http(state: &AppState, req: Request<Body>) -> (StatusCode, serde_json::Value) {
        let res = api_router(state.clone()).oneshot(req).await.unwrap();
        let status = res.status();
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    fn post_json(uri: &str, body: &str) -> Request<Body> {
        Request::post(uri)
            .header("content-type", "application/json")
            .header(APP_HEADER.0, APP_HEADER.1)
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    /// True when every card in every hand (bar `except_seat`'s) is a face-down
    /// placeholder. Judged by id, which `face_down` takes from the top of the
    /// u32 range - not by a missing suit, since a real Jester has no suit
    /// either and a leaked one would pass unnoticed.
    fn hands_are_hidden(game: &serde_json::Value, except_seat: Option<usize>) -> bool {
        game["players"].as_array().unwrap().iter().enumerate().all(|(i, p)| {
            Some(i) == except_seat
                || p["hand"].as_array().unwrap().iter().all(|c| c["id"].as_u64().unwrap() > (u32::MAX - 1000) as u64)
        })
    }

    #[tokio::test]
    async fn http_create_returns_the_room_and_never_a_token() {
        let state = test_state().await;
        let (status, cookie, body) =
            http_with_cookie(&state, post_json("/api/game", r#"{"num_players":2,"player_name":"Alice"}"#)).await;
        assert_eq!(status, StatusCode::OK);
        assert!(cookie.is_some(), "the browser is identified by its profile cookie instead");
        let id = body["id"].as_str().unwrap();
        assert_eq!(id.len(), 6);
        assert_eq!(body["state"]["you"], 0, "the creator is told they hold seat 0");
        assert_eq!(body["state"]["game"]["players"][0]["name"], "Alice");
        // The seat token stays on the server: not a field, not inside the room.
        assert!(body.get("token").is_none(), "no token field");
        let token = state.rooms.read().unwrap()[id].members[0].token.clone();
        assert!(token.len() >= 32);
        assert!(!body.to_string().contains(&token), "the response never carries the token");
        assert!(hands_are_hidden(&body["state"]["game"], Some(0)), "only the creator's own hand is visible");
        assert!(state.rooms.read().unwrap().contains_key(id), "the room is registered");
    }

    #[tokio::test]
    async fn http_create_with_a_bad_player_count_is_a_400_with_a_reason() {
        let state = test_state().await;
        let (status, body) = http(&state, post_json("/api/game", r#"{"num_players":9}"#)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["message"].as_str().unwrap().contains('9'));
        assert!(state.rooms.read().unwrap().is_empty());
    }

    #[tokio::test]
    async fn http_create_with_a_malformed_body_is_refused_and_creates_nothing() {
        let state = test_state().await;
        let (status, _) = http(&state, post_json("/api/game", "not json")).await;
        assert!(status.is_client_error(), "got {status}");
        let (status, _) = http(&state, post_json("/api/game", r#"{"player_name":"no count"}"#)).await;
        assert!(status.is_client_error(), "a missing num_players is refused, got {status}");
        assert!(state.rooms.read().unwrap().is_empty());
    }

    #[tokio::test]
    async fn http_join_unknown_code_is_a_404_naming_the_code() {
        let state = test_state().await;
        let (status, body) = http(&state, post_json("/api/game/NOSUCH/join", r#"{"name":"Bob"}"#)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body["message"].as_str().unwrap().contains("NOSUCH"));
    }

    #[tokio::test]
    async fn http_join_then_anonymous_read_hides_every_hand() {
        let state = test_state().await;
        let (_, created) = http(&state, post_json("/api/game", r#"{"num_players":2}"#)).await;
        let id = created["id"].as_str().unwrap().to_string();

        let (status, joined) = http(&state, post_json(&format!("/api/game/{id}/join"), r#"{"name":"Bob"}"#)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(joined["seat_index"], 1);
        assert_eq!(joined["spectator"], false);
        assert!(joined.get("token").is_none(), "the seat token stays on the server");
        let token = state.rooms.read().unwrap()[&id].members[1].token.clone();
        assert_eq!(seat_for_token(&state.rooms.read().unwrap()[&id], Some(&token)), Some(1));

        let (status, room) = http(&state, Request::get(format!("/api/game/{id}")).body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::OK);
        assert!(room["you"].is_null(), "an anonymous reader is nobody");
        assert!(hands_are_hidden(&room["game"], None), "an anonymous GET sees no hand at all");
        assert!(room["game"]["tavern_deck"].as_array().unwrap().iter().all(|c| c["suit"].is_null()));
    }

    #[tokio::test]
    async fn http_unknown_api_route_is_a_404() {
        let state = test_state().await;
        let (status, _) = http(&state, Request::get("/api/nope").body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    // ---- WebSocket: handle_socket end to end ----
    //
    // `should_apply` and `apply_action` are covered as pure functions above;
    // these cover what's left in the handler - token resolution, the initial
    // snapshot, fan-out to every connection, errors going only to the sender,
    // and persistence - against a real server on an ephemeral port.

    use tokio_tungstenite::tungstenite::Message as WsMessage;

    type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

    async fn serve(state: &AppState) -> std::net::SocketAddr {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = api_router(state.clone());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        addr
    }

    async fn connect(addr: std::net::SocketAddr, id: &str, token: Option<&str>) -> Ws {
        let url = match token {
            Some(t) => format!("ws://{addr}/api/ws/{id}?token={t}"),
            None => format!("ws://{addr}/api/ws/{id}"),
        };
        tokio_tungstenite::connect_async(url).await.unwrap().0
    }

    /// Next server message as JSON, failing the test if none arrives promptly.
    async fn recv(ws: &mut Ws) -> serde_json::Value {
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(5), ws.next())
                .await
                .expect("timed out waiting for a server message")
                .expect("socket closed")
                .unwrap();
            if let WsMessage::Text(text) = frame {
                return serde_json::from_str(text.as_str()).unwrap();
            }
        }
    }

    /// Asserts the server sends nothing on this connection for a moment.
    async fn assert_silent(ws: &mut Ws, why: &str) {
        if let Ok(Some(Ok(frame))) = tokio::time::timeout(Duration::from_millis(300), ws.next()).await {
            panic!("{why}, but got {frame:?}");
        }
    }

    async fn send(ws: &mut Ws, action: serde_json::Value) {
        ws.send(WsMessage::Text(action.to_string().into())).await.unwrap();
    }

    /// A 2-player room with both seats claimed; returns (id, host token, joiner token).
    async fn two_seat_room(state: &AppState) -> (String, String, String) {
        let created = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 2, player_name: Some("Alice".into()), daily: false }))
            .await
            .unwrap()
            .0;
        let joined = join_game_seat(Path(created.id.clone()), State(state.clone()), Json(JoinRequest { name: Some("Bob".into()) }))
            .await
            .unwrap()
            .0;
        (created.id, created.token, joined.token)
    }

    #[tokio::test]
    async fn ws_first_frame_is_the_room_as_this_seat_may_see_it() {
        let state = test_state().await;
        let (id, _, bob_token) = two_seat_room(&state).await;
        let addr = serve(&state).await;

        let mut bob = connect(addr, &id, Some(&bob_token)).await;
        let msg = recv(&mut bob).await;
        assert_eq!(msg["type"], "State");
        assert_eq!(msg["payload"]["you"], 1, "the seat comes from the token");
        let game = &msg["payload"]["game"];
        assert!(game["players"][1]["hand"].as_array().unwrap().iter().all(|c| !c["suit"].is_null()), "Bob sees his own hand");
        assert!(hands_are_hidden(game, Some(1)), "and nobody else's");
    }

    #[tokio::test]
    async fn ws_a_join_reaches_players_already_at_the_table() {
        // The reported bug: the host's roster read "P2 P3 P4" after named
        // players joined, because a join was saved but never sent out.
        let state = test_state().await;
        let created = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 3, player_name: Some("Alice".into()), daily: false }))
            .await
            .unwrap()
            .0;
        let addr = serve(&state).await;
        let mut alice = connect(addr, &created.id, Some(&created.token)).await;
        recv(&mut alice).await; // initial snapshot

        let bob = join_game_seat(Path(created.id.clone()), State(state.clone()), Json(JoinRequest { name: Some("Bob".into()) }))
            .await
            .unwrap()
            .0;
        let msg = recv(&mut alice).await;
        assert_eq!(msg["type"], "State");
        let payload = &msg["payload"];
        assert_eq!(payload["game"]["players"][bob.seat_index]["name"], "Bob", "Alice sees Bob's name without anyone moving");
        assert_eq!(payload["you"], 0, "still redacted for Alice's own seat");
        assert!(hands_are_hidden(&payload["game"], Some(0)), "and Bob's hand stays hidden");
        assert!(payload["members"].as_array().unwrap().iter().all(|m| m.get("token").is_none()), "no token in the broadcast");
    }

    #[tokio::test]
    async fn ws_without_a_token_watches_and_is_refused_silently() {
        let state = test_state().await;
        let (id, alice_token, _) = two_seat_room(&state).await;
        let addr = serve(&state).await;

        let mut alice = connect(addr, &id, Some(&alice_token)).await;
        recv(&mut alice).await; // initial snapshot
        let mut stranger = connect(addr, &id, None).await;
        let msg = recv(&mut stranger).await;
        assert!(msg["payload"]["you"].is_null(), "no token, no seat");

        // Claiming a seat in the body buys nothing: identity is the socket's.
        send(&mut stranger, serde_json::json!({ "type": "SetName", "payload": { "seat": 0, "name": "Mallory" } })).await;
        assert_silent(&mut alice, "a refused action must not be broadcast").await;
        assert_silent(&mut stranger, "a refused action gets no reply either").await;
        assert_eq!(state.rooms.read().unwrap()[&id].members[0].name, "Alice");
    }

    #[tokio::test]
    async fn ws_a_rename_reaches_every_connection_and_is_persisted() {
        let state = test_state().await;
        let (id, alice_token, bob_token) = two_seat_room(&state).await;
        let addr = serve(&state).await;

        let mut alice = connect(addr, &id, Some(&alice_token)).await;
        let mut bob = connect(addr, &id, Some(&bob_token)).await;
        recv(&mut alice).await;
        recv(&mut bob).await;

        send(&mut bob, serde_json::json!({ "type": "SetName", "payload": { "seat": 1, "name": "Robert" } })).await;
        for ws in [&mut alice, &mut bob] {
            let msg = recv(ws).await;
            assert_eq!(msg["type"], "State");
            assert_eq!(msg["payload"]["game"]["players"][1]["name"], "Robert");
        }

        let (stored,): (String,) = sqlx::query_as("SELECT state_json FROM games WHERE id = ?1")
            .bind(&id)
            .fetch_one(&state.db)
            .await
            .unwrap();
        assert!(stored.contains("Robert"), "the room is written through to the database");
        let (history,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM game_history WHERE game_id = ?1 AND action_type = 'set_name'")
            .bind(&id)
            .fetch_one(&state.db)
            .await
            .unwrap();
        assert_eq!(history, 1, "and recorded in the history");
    }

    #[tokio::test]
    async fn ws_a_rejected_play_is_reported_to_the_sender_only() {
        let state = test_state().await;
        let (id, alice_token, bob_token) = two_seat_room(&state).await;
        let addr = serve(&state).await;
        // GameState::new picks the starting seat at random; whoever it is acts.
        let current = state.rooms.read().unwrap()[&id].game.current_player_index;
        let (actor_token, watcher_token) = if current == 0 { (&alice_token, &bob_token) } else { (&bob_token, &alice_token) };

        let mut actor = connect(addr, &id, Some(actor_token)).await;
        let mut watcher = connect(addr, &id, Some(watcher_token)).await;
        recv(&mut actor).await;
        recv(&mut watcher).await;

        send(&mut actor, serde_json::json!({ "type": "PlayCards", "payload": { "indices": [99] } })).await;
        let reply = recv(&mut actor).await;
        assert_eq!(reply["type"], "Error");
        assert_eq!(reply["payload"]["action"], "play_cards");
        assert!(!reply["payload"]["message"].as_str().unwrap().is_empty());
        // The attempt still round-trips the (unchanged) room to everyone, but
        // the Error itself is never broadcast.
        let seen = recv(&mut watcher).await;
        assert_eq!(seen["type"], "State", "the other seat never hears about the mistake");
    }

    #[tokio::test]
    async fn ws_chat_is_credited_to_the_connection_not_the_body() {
        let state = test_state().await;
        let (id, alice_token, bob_token) = two_seat_room(&state).await;
        let addr = serve(&state).await;

        let mut alice = connect(addr, &id, Some(&alice_token)).await;
        let mut bob = connect(addr, &id, Some(&bob_token)).await;
        recv(&mut alice).await;
        recv(&mut bob).await;

        // An extra "seat" field in the payload is simply not part of SendChat.
        send(&mut bob, serde_json::json!({ "type": "SendChat", "payload": { "text": "hi all", "seat": 0 } })).await;
        let msg = recv(&mut alice).await;
        let chat = msg["payload"]["chat"].as_array().unwrap();
        assert_eq!(chat.len(), 1);
        assert_eq!(chat[0]["seat"], 1);
        assert_eq!(chat[0]["name"], "Bob");
        assert_eq!(chat[0]["text"], "hi all");
    }

    // ---- Re-deal seats people who are actually here ----

    #[test]
    fn a_smaller_redeal_seats_a_connected_player_over_a_newer_absent_one() {
        // The reported case: 4 seats re-dealt as 3. The "ghost" in seat 2
        // joined most recently but isn't connected (a stale seat from a join on
        // another device); the player in seat 3 is at the table. Recency alone
        // benched the real player and seated the ghost.
        let mut room = Room {
            id: "GHOST".to_string(),
            members: vec![
                Member { seat: 0, name: "Host".to_string(), host: true, token: "t0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: "t1".to_string(), joined_seq: 1 },
                Member { seat: 3, name: "Dana".to_string(), host: false, token: "t3".to_string(), joined_seq: 2 },
                Member { seat: 2, name: "Ghost".to_string(), host: false, token: "t2".to_string(), joined_seq: 3 },
            ],
            game: GameState::new(4),
            chat: Vec::new(),
            live: HashMap::from([("t0".to_string(), 1), ("t1".to_string(), 1), ("t3".to_string(), 1)]),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };

        deal_new_game(&mut room, 3);

        let seat_of = |name: &str| room.members.iter().find(|m| m.name == name).unwrap().seat;
        assert!(seat_of("Dana") < 3, "the connected player gets a seat at the new table");
        assert_eq!(seat_of("Ghost"), 3, "the absent member watches");
        assert!(seat_of("Host") < 3 && seat_of("Bob") < 3);
        assert!(room.game.players.iter().any(|p| p.name == "Dana"));
        assert!(room.game.players.iter().all(|p| p.name != "Ghost"));
    }

    #[test]
    fn with_nobody_connected_a_redeal_still_falls_back_to_recency() {
        // Right after a restart nobody has reconnected yet; the old ordering
        // must still decide who plays (where they sit is shuffled).
        let mut room = Room {
            id: "COLD".to_string(),
            members: vec![
                Member { seat: 0, name: "Host".to_string(), host: true, token: "t0".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Early".to_string(), host: false, token: "t1".to_string(), joined_seq: 1 },
                Member { seat: 2, name: "Late".to_string(), host: false, token: "t2".to_string(), joined_seq: 2 },
            ],
            game: GameState::new(3),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        deal_new_game(&mut room, 2);
        let seat_of = |name: &str| room.members.iter().find(|m| m.name == name).unwrap().seat;
        assert!(seat_of("Late") < 2, "the newer arrival plays");
        assert_eq!(seat_of("Early"), 2);
    }

    #[tokio::test]
    async fn ws_a_redeal_seats_the_players_who_are_connected() {
        // End to end over real sockets: four joins, one of which never
        // connects, then the host re-deals for three.
        let state = test_state().await;
        let host = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 4, player_name: Some("Host".into()), daily: false }))
            .await
            .unwrap()
            .0;
        let join = |name: &'static str| {
            let state = state.clone();
            let id = host.id.clone();
            async move {
                join_game_seat(Path(id), State(state), Json(JoinRequest { name: Some(name.into()) }))
                    .await
                    .unwrap()
                    .0
            }
        };
        let bob = join("Bob").await;
        let dana = join("Dana").await;
        let _ghost = join("Ghost").await; // newest arrival, never connects

        let addr = serve(&state).await;
        let mut host_ws = connect(addr, &host.id, Some(&host.token)).await;
        let mut bob_ws = connect(addr, &host.id, Some(&bob.token)).await;
        let mut dana_ws = connect(addr, &host.id, Some(&dana.token)).await;
        for ws in [&mut host_ws, &mut bob_ws, &mut dana_ws] {
            recv(ws).await;
        }

        send(&mut host_ws, serde_json::json!({ "type": "NewGame", "payload": { "num_players": 3 } })).await;
        let msg = recv(&mut dana_ws).await;
        let you = msg["payload"]["you"].as_u64().unwrap();
        assert!(you < 3, "Dana is connected, so she plays (got seat {you})");
        let ghost_seat = msg["payload"]["members"]
            .as_array()
            .unwrap()
            .iter()
            .find(|m| m["name"] == "Ghost")
            .unwrap()["seat"]
            .as_u64()
            .unwrap();
        assert_eq!(ghost_seat, 3, "the member who never connected watches");
    }

    #[tokio::test]
    async fn ws_closing_a_connection_stops_counting_it_as_present() {
        let state = test_state().await;
        let (id, alice_token, _) = two_seat_room(&state).await;
        let addr = serve(&state).await;

        let mut alice = connect(addr, &id, Some(&alice_token)).await;
        recv(&mut alice).await;
        assert_eq!(state.rooms.read().unwrap()[&id].live.get(&alice_token), Some(&1));

        alice.close(None).await.unwrap();
        // The server notices the close asynchronously.
        let deadline = Instant::now() + Duration::from_secs(5);
        while state.rooms.read().unwrap()[&id].live.contains_key(&alice_token) {
            assert!(Instant::now() < deadline, "the closed connection was never un-counted");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    #[tokio::test]
    async fn ws_an_open_connection_follows_its_player_to_a_new_seat_after_a_redeal() {
        // The socket used to resolve its seat once, on connect. A re-deal
        // moves seats, so afterwards every open connection was shown - and
        // authorized as - whoever inherited its *old* seat number. Dana starts
        // in seat 3, which a 3-player re-deal is guaranteed to take from her.
        let state = test_state().await;
        let host = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 4, player_name: Some("Host".into()), daily: false }))
            .await
            .unwrap()
            .0;
        let mut tokens = HashMap::new();
        for name in ["Bob", "Dana", "Ghost"] {
            let joined = join_game_seat(Path(host.id.clone()), State(state.clone()), Json(JoinRequest { name: Some(name.into()) }))
                .await
                .unwrap()
                .0;
            tokens.insert(name, joined.token);
        }
        {
            let mut rooms = state.rooms.write().unwrap();
            let room = rooms.get_mut(&host.id).unwrap();
            for m in room.members.iter_mut() {
                m.seat = match m.name.as_str() { "Host" => 0, "Bob" => 1, "Ghost" => 2, _ => 3 };
            }
        }

        let addr = serve(&state).await;
        let mut host_ws = connect(addr, &host.id, Some(&host.token)).await;
        let mut bob_ws = connect(addr, &host.id, Some(&tokens["Bob"])).await;
        let mut dana_ws = connect(addr, &host.id, Some(&tokens["Dana"])).await;
        recv(&mut host_ws).await;
        recv(&mut bob_ws).await;
        assert_eq!(recv(&mut dana_ws).await["payload"]["you"], 3, "Dana starts in seat 3");

        // Host, then connected newest-first (Dana, Bob), then the absent Ghost.
        send(&mut host_ws, serde_json::json!({ "type": "NewGame", "payload": { "num_players": 3 } })).await;
        let dana_view = recv(&mut dana_ws).await;
        let bob_view = recv(&mut bob_ws).await;
        recv(&mut host_ws).await;

        // Seats are shuffled, so read where the re-deal put them. Host, Dana
        // and Bob play (connected, newest first); the absent Ghost watches.
        let seat_of = |name: &str| state.rooms.read().unwrap()[&host.id].members.iter().find(|m| m.name == name).unwrap().seat;
        let (dana, bob) = (seat_of("Dana"), seat_of("Bob"));
        assert!(dana < 3 && bob < 3);
        assert_eq!(seat_of("Ghost"), 3, "the absent member watches");
        assert_eq!(dana_view["payload"]["you"], dana, "Dana's connection learns her new seat");
        assert_eq!(bob_view["payload"]["you"], bob, "and Bob's his");
        let game = &dana_view["payload"]["game"];
        // Checked by id, not suit: a 3-player deck has a Jester, which has no
        // suit even face up. Face-down placeholders take ids from the top of
        // the u32 range (see `face_down`).
        let face_down = |c: &serde_json::Value| c["id"].as_u64().unwrap() > (u32::MAX - 1000) as u64;
        assert!(game["players"][dana]["hand"].as_array().unwrap().iter().all(|c| !face_down(c)), "Dana sees her own new hand");
        assert!(hands_are_hidden(game, Some(dana)), "and nobody else's - not the hand of the seat she used to hold");

        // Acting goes through the new seat too: her chat is credited to it.
        send(&mut dana_ws, serde_json::json!({ "type": "SendChat", "payload": { "text": "moved" } })).await;
        let seen = recv(&mut host_ws).await;
        let chat = seen["payload"]["chat"].as_array().unwrap();
        let last = chat.last().unwrap();
        assert_eq!((last["seat"].as_u64(), last["name"].as_str()), (Some(dana as u64), Some("Dana")));
    }

    // ---- Web Push: who is pushed, the endpoints, and the whole path ----

    use base64::Engine as _;
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;

    fn test_vapid() -> Arc<push::Vapid> {
        Arc::new(push::Vapid::new(&B64.encode(push::random_secret_key().to_bytes()), "mailto:ops@example.com").unwrap())
    }

    /// A 2-player room where the turn has just passed from Alice (seat 0) to
    /// Bob (seat 1), who has a push subscription. `before` is the pre-action
    /// (seed, current) - i.e. it was Alice's turn.
    fn push_room() -> (Room, (u64, usize)) {
        let mut room = Room {
            id: "PUSHY".to_string(),
            members: vec![
                Member { seat: 0, name: "Alice".to_string(), host: true, token: "ta".to_string(), joined_seq: 0 },
                Member { seat: 1, name: "Bob".to_string(), host: false, token: "tb".to_string(), joined_seq: 1 },
            ],
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::from([("ta".to_string(), 1)]),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        let (_, _, sub) = push::tests::subscribed_browser("https://fcm.googleapis.com/fcm/send/bob");
        room.push_subs.insert("tb".to_string(), sub);
        room.game.current_player_index = 1;
        let before = (room.game.seed, 0);
        (room, before)
    }

    #[test]
    fn the_turn_reaching_an_absent_subscriber_pushes_to_them() {
        let (room, before) = push_room();
        let (token, _) = turn_push_target(before, &room).expect("Bob should be pushed");
        assert_eq!(token, "tb");
    }

    #[test]
    fn nobody_is_pushed_when_they_have_the_page_open() {
        // A live socket means the page is running: the chime and the page's
        // own notification cover it, and iOS penalises pushes that don't show.
        let (mut room, before) = push_room();
        room.live.insert("tb".to_string(), 1);
        assert!(turn_push_target(before, &room).is_none());
    }

    #[test]
    fn nobody_is_pushed_when_the_turn_did_not_move() {
        let (room, _) = push_room();
        assert!(turn_push_target((room.game.seed, 1), &room).is_none(), "still Bob's turn: no new arrival");
    }

    #[test]
    fn a_new_deal_counts_as_the_turn_arriving() {
        // Same seat before and after, but a different deal.
        let (room, _) = push_room();
        assert!(turn_push_target((room.game.seed.wrapping_add(1), 1), &room).is_some());
    }

    #[test]
    fn nobody_is_pushed_without_a_subscription_solo_or_once_the_game_is_over() {
        let (mut room, before) = push_room();
        room.push_subs.clear();
        assert!(turn_push_target(before, &room).is_none(), "no subscription");

        let (mut room, before) = push_room();
        room.game.status = GameStatus::Lost("test".into());
        assert!(turn_push_target(before, &room).is_none(), "game over");

        let (mut room, _) = push_room();
        room.game = GameState::new(1);
        room.members.truncate(1);
        room.push_subs.insert("ta".to_string(), room.push_subs["tb"].clone());
        room.live.clear();
        assert!(turn_push_target((room.game.seed.wrapping_add(1), 0), &room).is_none(), "solo");
    }

    #[tokio::test]
    async fn http_push_key_is_404_until_configured() {
        let mut state = test_state().await;
        let (status, _) = http(&state, Request::get("/api/push/key").body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        state.push = Some(test_vapid());
        let (status, body) = http(&state, Request::get("/api/push/key").body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["key"], state.push.as_ref().unwrap().public_key);
    }

    #[tokio::test]
    async fn http_subscribing_needs_a_seat_token_and_a_real_push_service() {
        let state = test_state().await;
        let (id, alice_token, _) = two_seat_room(&state).await;
        let uri = format!("/api/game/{id}/push");
        let (_, _, good) = push::tests::subscribed_browser("https://fcm.googleapis.com/fcm/send/alice");
        let request = |token: &str, sub: serde_json::Value| {
            post_json(&uri, &serde_json::json!({ "token": token, "subscription": sub }).to_string())
        };

        let (status, _) = http(&state, request("not-a-token", serde_json::to_value(&good).unwrap())).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "no seat, no subscription");

        let mut aimed_inside = good.clone();
        aimed_inside.endpoint = "https://127.0.0.1/admin".into();
        let (status, body) = http(&state, request(&alice_token, serde_json::to_value(&aimed_inside).unwrap())).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["message"].as_str().unwrap().contains("not a known push service"));

        let (status, _) = http(&state, request(&alice_token, serde_json::to_value(&good).unwrap())).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(state.rooms.read().unwrap()[&id].push_subs.get(&alice_token), Some(&good));
        let (stored,): (String,) = sqlx::query_as("SELECT state_json FROM games WHERE id = ?1").bind(&id).fetch_one(&state.db).await.unwrap();
        assert!(stored.contains("fcm/send/alice"), "persisted, so it survives the idle shutdown");

        let (status, _) = http(&state, request(&alice_token, serde_json::Value::Null)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(state.rooms.read().unwrap()[&id].push_subs.is_empty(), "null unsubscribes");
    }

    #[tokio::test]
    async fn the_snapshot_never_carries_a_push_subscription() {
        let (room, _) = push_room();
        let json = serde_json::to_string(&redact_for(&snapshot(&room), None)).unwrap();
        assert!(!json.contains("fcm.googleapis.com"), "subscriptions are capability URLs; clients never see them");
    }

    #[tokio::test]
    async fn ws_the_turn_reaching_a_player_whose_page_is_closed_sends_them_a_push() {
        // End to end: Alice is connected, Bob only subscribed. Alice re-deals
        // having started the last game, so Bob starts - the turn reaches Bob with no
        // page open, so the (fake) push service receives an encrypted push
        // that Bob's browser key decrypts.
        let service = push::tests::fake_push_service(201).await;
        let mut state = test_state().await;
        state.push = Some(test_vapid());
        let (id, alice_token, bob_token) = two_seat_room(&state).await;
        let (bob_secret, bob_auth, bob_sub) = push::tests::subscribed_browser(&service.endpoint);
        {
            let mut rooms = state.rooms.write().unwrap();
            let room = rooms.get_mut(&id).unwrap();
            // Inserted directly: the validator would (rightly) refuse a
            // 127.0.0.1 endpoint, which is all a test push service can be.
            room.push_subs.insert(bob_token.clone(), bob_sub);
            room.last_starter = Some(0); // Alice went first, so Bob starts the next deal
        }
        let addr = serve(&state).await;
        let mut alice = connect(addr, &id, Some(&alice_token)).await;
        recv(&mut alice).await;

        send(&mut alice, serde_json::json!({ "type": "NewGame", "payload": { "num_players": 2 } })).await;
        let msg = recv(&mut alice).await;
        // Seats are shuffled: Bob is whichever of the two Alice isn't in.
        let bob_seat = 1 - msg["payload"]["you"].as_u64().unwrap();
        assert_eq!(msg["payload"]["game"]["current_player_index"].as_u64(), Some(bob_seat), "Bob starts the new deal");

        let deadline = Instant::now() + Duration::from_secs(5);
        while service.received.lock().unwrap().is_empty() {
            assert!(Instant::now() < deadline, "no push arrived");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let (_, body) = service.received.lock().unwrap()[0].clone();
        let payload: serde_json::Value = serde_json::from_slice(&push::tests::open(&body, &bob_secret, &bob_auth)).unwrap();
        assert_eq!(payload["title"], "King Killer - it's your turn");
        assert_eq!(payload["url"], format!("/?game={id}"));
        assert_eq!(payload["tag"], "king-killer-turn");
    }

    #[tokio::test]
    async fn ws_a_subscription_the_push_service_dropped_is_forgotten() {
        let service = push::tests::fake_push_service(410).await;
        let mut state = test_state().await;
        state.push = Some(test_vapid());
        let (id, alice_token, bob_token) = two_seat_room(&state).await;
        let (_, _, bob_sub) = push::tests::subscribed_browser(&service.endpoint);
        {
            let mut rooms = state.rooms.write().unwrap();
            let room = rooms.get_mut(&id).unwrap();
            room.push_subs.insert(bob_token.clone(), bob_sub);
            room.last_starter = Some(0);
        }
        let addr = serve(&state).await;
        let mut alice = connect(addr, &id, Some(&alice_token)).await;
        recv(&mut alice).await;
        send(&mut alice, serde_json::json!({ "type": "NewGame", "payload": { "num_players": 2 } })).await;
        recv(&mut alice).await;

        let deadline = Instant::now() + Duration::from_secs(5);
        while state.rooms.read().unwrap()[&id].push_subs.contains_key(&bob_token) {
            assert!(Instant::now() < deadline, "the dead subscription was kept");
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    // ---- Undo ----

    /// Alice (seat 0) to act against a Jack of Clubs, with known hands, Tavern
    /// and discard pile.
    fn undo_room() -> Room {
        let mut room = dealt_room();
        let mut game = GameState::new_with_seed(42, 2);
        game.active_enemy = Some(Enemy::new(Card::new(Suit::Clubs, Rank::Jack, 900)));
        game.players[0].hand = vec![
            Card::new(Suit::Hearts, Rank::Number(5), 901),
            Card::new(Suit::Diamonds, Rank::Number(3), 902),
            Card::new(Suit::Spades, Rank::Number(4), 903),
            Card::new(Suit::Hearts, Rank::Number(10), 904),
            Card::new(Suit::Spades, Rank::Number(10), 905),
        ];
        game.players[1].hand = vec![
            Card::new(Suit::Clubs, Rank::Number(2), 906),
            Card::new(Suit::Clubs, Rank::Number(10), 907),
        ];
        game.tavern_deck = (0..6).map(|i| Card::new(Suit::Clubs, Rank::Number(9), 910 + i)).collect();
        game.discard_pile = (0..6).map(|i| Card::new(Suit::Spades, Rank::Number(8), 920 + i)).collect();
        game.current_player_index = 0;
        game.players[0].name = "Alice".to_string();
        game.players[1].name = "Bob".to_string();
        room.game = game;
        room
    }

    fn act(room: &mut Room, action: GameAction, seat: usize) -> Result<(), String> {
        assert!(should_apply(&action, Some(seat), Some(room)), "{action:?} from seat {seat} should be allowed");
        apply_action(room, &action, Some(seat))
    }

    fn hand_ids(room: &Room, seat: usize) -> Vec<u32> {
        room.game.players[seat].hand.iter().map(|c| c.id).collect()
    }

    #[test]
    fn a_hearts_play_can_be_undone_by_the_player_who_made_it() {
        let mut room = undo_room();
        let before = room.game.clone();
        act(&mut room, GameAction::PlayCards { indices: vec![0] }, 0).unwrap();
        assert_eq!(room.game.tavern_deck.len(), before.tavern_deck.len() + 5, "the heal happened");
        assert_eq!(snapshot(&room).undo_seat, Some(0), "the table can see Alice may undo");

        assert!(!should_apply(&GameAction::Undo, Some(1), Some(&room)), "Bob can't undo Alice's move");
        assert!(!should_apply(&GameAction::Undo, None, Some(&room)), "nor can a watcher");

        act(&mut room, GameAction::Undo, 0).unwrap();
        assert_eq!(hand_ids(&room, 0), before.players[0].hand.iter().map(|c| c.id).collect::<Vec<_>>());
        assert_eq!(room.game.tavern_deck.len(), before.tavern_deck.len());
        assert_eq!(room.game.rng, before.rng, "the shuffle is rewound too");
        assert_eq!(room.game.phase, TurnPhase::AwaitingPlay);
        let last = room.game.game_log.last().unwrap();
        assert_eq!((last.kind, last.player), (LogKind::Undone, Some(0)), "the undo is announced");
        assert_eq!(snapshot(&room).undo_seat, None);
        assert!(!should_apply(&GameAction::Undo, Some(0), Some(&room)), "nothing left to undo");
    }

    #[test]
    fn a_whole_turn_can_be_undone_step_by_step_until_the_next_player_acts() {
        let mut room = undo_room();
        let start = hand_ids(&room, 0);
        act(&mut room, GameAction::Yield, 0).unwrap();
        act(&mut room, GameAction::DiscardCards { indices: vec![3] }, 0).unwrap();
        assert_eq!(room.game.current_player_index, 1, "the turn has passed to Bob");
        assert_eq!(snapshot(&room).undo_seat, Some(0), "but Alice can still take it back");

        act(&mut room, GameAction::Undo, 0).unwrap();
        assert!(matches!(room.game.phase, TurnPhase::AwaitingDiscard { .. }), "back to paying the hit");
        assert_eq!(room.game.current_player_index, 0);
        act(&mut room, GameAction::Undo, 0).unwrap();
        assert_eq!(room.game.phase, TurnPhase::AwaitingPlay, "and back before the yield");
        assert_eq!(hand_ids(&room, 0), start);
    }

    #[test]
    fn the_next_player_acting_ends_the_previous_player_s_undo() {
        let mut room = undo_room();
        act(&mut room, GameAction::Yield, 0).unwrap();
        act(&mut room, GameAction::DiscardCards { indices: vec![3] }, 0).unwrap();
        act(&mut room, GameAction::PlayCards { indices: vec![0] }, 1).unwrap(); // Bob's Clubs 2

        assert!(!should_apply(&GameAction::Undo, Some(0), Some(&room)), "Alice's moves are settled");
        assert_eq!(room.undo.len(), 1, "only Bob's play is left to undo");
        assert_eq!(snapshot(&room).undo_seat, Some(1));
    }

    #[test]
    fn a_move_that_reveals_cards_can_not_be_undone() {
        let mut room = undo_room();
        act(&mut room, GameAction::PlayCards { indices: vec![1] }, 0).unwrap(); // Diamonds 3 draws
        assert!(room.undo.is_empty(), "a draw is final");
        assert_eq!(snapshot(&room).undo_seat, None);
    }

    #[test]
    fn a_reveal_also_settles_the_moves_before_it() {
        // Undoing past a draw would pull the drawn cards back out of a hand,
        // so the earlier points go too.
        let mut room = undo_room();
        room.game.active_enemy.as_mut().unwrap().current_health = 40; // survive both hits
        act(&mut room, GameAction::Yield, 0).unwrap();
        assert_eq!(room.undo.len(), 1);
        act(&mut room, GameAction::DiscardCards { indices: vec![3] }, 0).unwrap();
        assert_eq!(room.undo.len(), 2);
        room.game.current_player_index = 0; // let Alice go again, as after a Jester choice
        room.game.phase = TurnPhase::AwaitingPlay;
        act(&mut room, GameAction::PlayCards { indices: vec![1] }, 0).unwrap(); // Diamonds 3 draws
        assert!(room.undo.is_empty());
    }

    #[test]
    fn a_rename_survives_an_undo() {
        let mut room = undo_room();
        act(&mut room, GameAction::PlayCards { indices: vec![2] }, 0).unwrap();
        act(&mut room, GameAction::SetName { seat: 0, name: "Alicia".to_string() }, 0).unwrap();
        assert_eq!(snapshot(&room).undo_seat, Some(0), "a rename isn't a move");
        act(&mut room, GameAction::Undo, 0).unwrap();
        assert_eq!(room.game.players[0].name, "Alicia");
    }

    #[test]
    fn a_new_deal_clears_the_undo_stack() {
        let mut room = undo_room();
        act(&mut room, GameAction::PlayCards { indices: vec![2] }, 0).unwrap();
        act(&mut room, GameAction::NewGame { num_players: 2 }, 0).unwrap();
        assert!(room.undo.is_empty());
    }

    #[test]
    fn the_undo_stack_keeps_only_the_newest_points() {
        let mut room = undo_room();
        let before = room.game.clone();
        for _ in 0..UNDO_DEPTH + 3 {
            record_undo_point(&mut room, Some(0), before.clone());
        }
        assert_eq!(room.undo.len(), UNDO_DEPTH);
    }

    #[test]
    fn a_failed_move_leaves_the_undo_stack_alone() {
        let mut room = undo_room();
        act(&mut room, GameAction::PlayCards { indices: vec![2] }, 0).unwrap();
        assert!(matches!(room.game.phase, TurnPhase::AwaitingDiscard { .. }));
        assert!(act(&mut room, GameAction::DiscardCards { indices: vec![0] }, 0).is_err(), "5 doesn't pay 10");
        assert_eq!(room.undo.len(), 1);
        assert_eq!(action_type(&GameAction::Undo), "undo");
    }

    // ---- Profiles, results and the leaderboard ----

    /// Sends a request through the real router and returns the status, the
    /// profile cookie it set (name=value, ready to send back) and the body.
    async fn http_with_cookie(state: &AppState, req: Request<Body>) -> (StatusCode, Option<String>, serde_json::Value) {
        let res = api_router(state.clone()).oneshot(req).await.unwrap();
        let status = res.status();
        let cookie = res
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .find(|v| v.starts_with(profiles::PROFILE_COOKIE))
            .map(|v| v.split(';').next().unwrap().to_string());
        let bytes = axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap();
        (status, cookie, serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null))
    }

    fn post_json_with_cookie(uri: &str, body: &str, cookie: &str) -> Request<Body> {
        let mut req = post_json(uri, body);
        req.headers_mut().insert("cookie", cookie.parse().unwrap());
        req
    }

    async fn player_rows(state: &AppState) -> Vec<(i64, String)> {
        sqlx::query_as("SELECT id, name FROM players ORDER BY id").fetch_all(&state.db).await.unwrap()
    }

    #[tokio::test]
    async fn http_a_post_without_the_app_header_is_refused() {
        let state = test_state().await;
        let req = Request::post("/api/game")
            .header("content-type", "application/json")
            .body(Body::from(r#"{"num_players":2}"#))
            .unwrap();
        let (status, body) = http(&state, req).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert!(body["message"].as_str().unwrap().contains("X-Requested-With"));
        assert!(state.rooms.read().unwrap().is_empty(), "nothing was created");
    }

    #[tokio::test]
    async fn http_one_profile_follows_a_browser_across_rooms() {
        let state = test_state().await;
        let (status, cookie, created) =
            http_with_cookie(&state, post_json("/api/game", r#"{"num_players":2,"player_name":"Alice"}"#)).await;
        assert_eq!(status, StatusCode::OK);
        let cookie = cookie.expect("creating a game issues the profile cookie");
        assert_eq!(player_rows(&state).await, vec![(1, "Alice".to_string())]);

        // The same browser joins another room under a new name: same profile,
        // renamed, and no second row for her.
        let (_, _, other) = http_with_cookie(&state, post_json("/api/game", r#"{"num_players":2}"#)).await;
        let other_id = other["id"].as_str().unwrap();
        let (status, _, _) = http_with_cookie(
            &state,
            post_json_with_cookie(&format!("/api/game/{other_id}/join"), r#"{"name":"Ally"}"#, &cookie),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let rows = player_rows(&state).await;
        assert_eq!(rows.len(), 2, "Alice, plus the cookieless creator of the second room");
        assert_eq!(rows[0], (1, "Ally".to_string()), "the rename followed her");

        let rooms = state.rooms.read().unwrap();
        let first = &rooms[created["id"].as_str().unwrap()];
        assert_eq!(first.profiles.get(&first.members[0].token), Some(&1));
        assert_eq!(rooms[other_id].profiles.values().filter(|&&id| id == 1).count(), 1);
    }

    #[tokio::test]
    async fn http_an_unknown_profile_cookie_gets_a_fresh_profile() {
        let state = test_state().await;
        let forged = format!("{}=forged", profiles::PROFILE_COOKIE);
        let (_, cookie, _) =
            http_with_cookie(&state, post_json_with_cookie("/api/game", r#"{"num_players":1}"#, &forged)).await;
        let cookie = cookie.expect("a new cookie replaces the unknown one");
        assert_ne!(cookie, forged);
        assert_eq!(player_rows(&state).await.len(), 1);
    }

    #[tokio::test]
    async fn http_the_secret_never_reaches_the_database() {
        let state = test_state().await;
        let (_, cookie, _) = http_with_cookie(&state, post_json("/api/game", r#"{"num_players":1}"#)).await;
        let secret = cookie.unwrap().split('=').nth(1).unwrap().to_string();
        let (hash,): (String,) = sqlx::query_as("SELECT secret_hash FROM players").fetch_one(&state.db).await.unwrap();
        assert_ne!(hash, secret);
        assert_eq!(hash.len(), 64, "a SHA-256 in hex");
    }

    /// A solo room whose one play wins the game: the last enemy has 1 health
    /// left and Alice holds a 5 of Hearts. Alice is linked to a profile.
    async fn one_play_from_winning(state: &AppState) -> (String, String) {
        let created = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 1, player_name: Some("Alice".into()), daily: false }))
            .await
            .unwrap()
            .0;
        let (player_id, _) = profiles::profile_for(&state.db, CookieJar::default(), Some("Alice"), new_token).await.unwrap();
        let mut rooms = state.rooms.write().unwrap();
        let room = rooms.get_mut(&created.id).unwrap();
        room.profiles.insert(created.token.clone(), player_id);
        let mut enemy = Enemy::new(Card::new(Suit::Spades, Rank::King, 500));
        enemy.current_health = 1;
        room.game.active_enemy = Some(enemy);
        room.game.castle_deck.clear();
        room.game.players[0].hand = vec![Card::new(Suit::Hearts, Rank::Number(5), 501)];
        room.game.current_player_index = 0;
        (created.id, created.token)
    }

    #[tokio::test]
    async fn ws_a_finished_game_is_recorded_once_and_shows_on_the_board() {
        let state = test_state().await;
        let (id, token) = one_play_from_winning(&state).await;
        let addr = serve(&state).await;
        let mut alice = connect(addr, &id, Some(&token)).await;
        recv(&mut alice).await;

        send(&mut alice, serde_json::json!({ "type": "PlayCards", "payload": { "indices": [0] } })).await;
        let msg = recv(&mut alice).await;
        assert_eq!(msg["payload"]["game"]["status"], "Won");

        // A later action on the finished game (a chat line) doesn't record it again.
        send(&mut alice, serde_json::json!({ "type": "SendChat", "payload": { "text": "gg" } })).await;
        recv(&mut alice).await;
        let (results,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM game_results").fetch_one(&state.db).await.unwrap();
        assert_eq!(results, 1);

        let (status, board) = http(&state, Request::get("/api/leaderboard").body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::OK);
        let solo = &board[0];
        assert_eq!(solo["player_count"], 1);
        assert_eq!(solo["players"][0]["names"][0], "Alice");
        assert_eq!(solo["players"][0]["wins"], 1);
        assert_eq!(solo["players"][0]["games"], 1);
        assert!(solo["teams"].as_array().unwrap().is_empty(), "solo has no teams");
        assert!(!board.to_string().contains(&token), "names only, never a token");
    }

    #[tokio::test]
    async fn recording_the_same_finish_twice_writes_one_result() {
        let state = test_state().await;
        let mut game = GameState::new_with_seed(9, 2);
        game.status = GameStatus::Lost("test".into());
        assert!(profiles::record_result(&state.db, "ROOM01", &game, &[None, None]).await.unwrap());
        assert!(!profiles::record_result(&state.db, "ROOM01", &game, &[None, None]).await.unwrap());
        game.status = GameStatus::InProgress;
        assert!(!profiles::record_result(&state.db, "ROOM02", &game, &[None, None]).await.unwrap(), "unfinished");
    }

    #[tokio::test]
    async fn the_board_ranks_teams_by_the_same_people_whatever_their_seats() {
        let state = test_state().await;
        let mut ids = Vec::new();
        for name in ["Ann", "Bo", "Cy"] {
            ids.push(profiles::profile_for(&state.db, CookieJar::default(), Some(name), new_token).await.unwrap().0);
        }
        // Ann+Bo win 3 of 3 (sitting either way round); Bo+Cy win 1 of 1.
        let tables = [[ids[0], ids[1]], [ids[1], ids[0]], [ids[0], ids[1]], [ids[1], ids[2]]];
        for (n, seats) in tables.iter().enumerate() {
            let mut game = GameState::new_with_seed(n as u64, 2);
            game.status = GameStatus::Won;
            profiles::record_result(&state.db, "ROOM", &game, &[Some(seats[0]), Some(seats[1])]).await.unwrap();
        }
        let boards = profiles::leaderboard(&state.db).await.unwrap();
        let two = &boards[1];
        assert_eq!(two.teams.len(), 2);
        assert_eq!(two.teams[0].names, ["Ann", "Bo"], "3 of 3 outranks 1 of 1");
        assert_eq!((two.teams[0].wins, two.teams[0].games), (3, 3));
        assert_eq!(two.teams[1].names, ["Bo", "Cy"]);
        assert_eq!(two.players[0].names, ["Bo"], "Bo won all four");
        assert_eq!(two.players[0].games, 4);
        assert!(boards[2].players.is_empty() && boards[3].players.is_empty());
    }

    #[tokio::test]
    async fn ws_a_rename_follows_the_profile() {
        let state = test_state().await;
        let (id, token) = one_play_from_winning(&state).await;
        let addr = serve(&state).await;
        let mut alice = connect(addr, &id, Some(&token)).await;
        recv(&mut alice).await;
        send(&mut alice, serde_json::json!({ "type": "SetName", "payload": { "seat": 0, "name": "Alicia" } })).await;
        recv(&mut alice).await;
        assert_eq!(player_rows(&state).await[0].1, "Alicia");
    }

    #[tokio::test]
    async fn a_member_from_before_profiles_is_linked_when_their_cookie_arrives() {
        let state = test_state().await;
        let created = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 1, player_name: None, daily: false }))
            .await
            .unwrap()
            .0;
        let (_, jar) = profiles::profile_for(&state.db, CookieJar::default(), Some("Old"), new_token).await.unwrap();
        link_existing_profile(&state, &created.id, &created.token, &jar).await;
        assert_eq!(state.rooms.read().unwrap()[&created.id].profiles.get(&created.token), Some(&1));

        // No cookie, nothing to link - and no profile is invented.
        let other = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 1, player_name: None, daily: false }))
            .await
            .unwrap()
            .0;
        link_existing_profile(&state, &other.id, &other.token, &CookieJar::default()).await;
        assert!(state.rooms.read().unwrap()[&other.id].profiles.is_empty());
        assert_eq!(player_rows(&state).await.len(), 1);
    }

    // ---- Hardening: headers, health, rate limits, message size ----

    async fn raw(router: Router, req: Request<Body>) -> axum::response::Response {
        router.oneshot(req).await.unwrap()
    }

    #[tokio::test]
    async fn every_response_carries_the_security_headers_the_page_included() {
        let state = test_state().await;
        let dist = std::env::temp_dir().join(format!("kk-dist-{}", new_token()));
        std::fs::create_dir_all(&dist).unwrap();
        std::fs::write(dist.join("index.html"), "<!doctype html><title>t</title>").unwrap();
        let app = app_router(state, dist.to_str().unwrap());

        for path in ["/", "/some/client/route", "/api/leaderboard"] {
            let res = raw(app.clone(), Request::get(path).header("host", "kk.example").body(Body::empty()).unwrap()).await;
            let h = res.headers();
            let csp = h["content-security-policy"].to_str().unwrap();
            assert!(csp.contains("script-src 'self'") && !csp.contains("unsafe-inline"), "{path}: {csp}");
            assert!(csp.contains("frame-ancestors 'none'"), "{path}");
            assert!(csp.contains("wss://kk.example"), "{path}: the socket's origin is allowed");
            assert_eq!(h["strict-transport-security"], "max-age=31536000", "{path}");
            assert_eq!(h["x-content-type-options"], "nosniff", "{path}");
            assert_eq!(h["referrer-policy"], "strict-origin-when-cross-origin", "{path}");
        }
        std::fs::remove_dir_all(&dist).unwrap();
    }

    #[tokio::test]
    async fn a_strange_host_header_cannot_inject_into_the_policy() {
        let state = test_state().await;
        let res = raw(
            app_router(state, "no-such-dist"),
            Request::get("/api/leaderboard").header("host", "evil.com; script-src *").body(Body::empty()).unwrap(),
        )
        .await;
        let csp = res.headers()["content-security-policy"].to_str().unwrap();
        assert!(!csp.contains("evil.com") && !csp.contains("script-src *"), "{csp}");
    }

    #[tokio::test]
    async fn puzzle_can_finish_with_database_closed() {
        let state = test_state().await;
        state.db.close().await;
        let req = Request::post("/api/puzzle")
            .header(APP_HEADER.0, APP_HEADER.1)
            .header("content-type", "application/json")
            .body(Body::from(r#"{"rule":"precision","seed":18,"path":"p1.d4.p4.d23.p2.p1.p1.p0."}"#))
            .unwrap();
        let (status, body) = http(&state, req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["Ok"]["status"], "Won", "{body}");
    }

    #[tokio::test]
    async fn health_reports_ok_without_counting_as_activity() {
        let state = test_state().await;
        let before = *state.last_activity.read().unwrap();
        let (status, body) = http(&state, Request::get("/api/health").body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["status"], "ok");
        assert!(body["commit"].is_string());
        assert_eq!(*state.last_activity.read().unwrap(), before, "health checks must not keep the server awake");
    }

    #[tokio::test]
    async fn health_fails_when_the_database_does() {
        let state = test_state().await;
        state.db.close().await;
        let (status, body) = http(&state, Request::get("/api/health").body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(body["message"], "The database is not answering");
    }

    #[tokio::test]
    async fn creating_rooms_too_fast_gets_429_with_retry_after() {
        let state = test_state().await;
        let create = || {
            let mut req = post_json("/api/game", r#"{"num_players":1}"#);
            req.headers_mut().insert("fly-client-ip", "203.0.113.7".parse().unwrap());
            req
        };
        for _ in 0..10 {
            assert_eq!(raw(api_router(state.clone()), create()).await.status(), StatusCode::OK);
        }
        let refused = raw(api_router(state.clone()), create()).await;
        assert_eq!(refused.status(), StatusCode::TOO_MANY_REQUESTS);
        let wait: u64 = refused.headers()["retry-after"].to_str().unwrap().parse().unwrap();
        assert!((1..=60).contains(&wait), "{wait}");
        assert_eq!(state.rooms.read().unwrap().len(), 10, "the refused request created nothing");

        // Another address isn't held back by the first.
        let mut other = post_json("/api/game", r#"{"num_players":1}"#);
        other.headers_mut().insert("fly-client-ip", "198.51.100.9".parse().unwrap());
        assert_eq!(raw(api_router(state.clone()), other).await.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn ws_an_oversized_message_closes_the_connection_unapplied() {
        let state = test_state().await;
        let (id, alice_token, _) = two_seat_room(&state).await;
        let addr = serve(&state).await;
        let mut alice = connect(addr, &id, Some(&alice_token)).await;
        recv(&mut alice).await;

        let huge = "x".repeat(WS_MAX_MESSAGE_BYTES + 1);
        let _ = alice.send(WsMessage::Text(serde_json::json!({ "type": "SendChat", "payload": { "text": huge } }).to_string().into())).await;
        let closed = tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                match alice.next().await {
                    None | Some(Err(_)) | Some(Ok(WsMessage::Close(_))) => return true,
                    Some(Ok(_)) => continue,
                }
            }
        })
        .await
        .unwrap_or(false);
        assert!(closed, "the server drops a connection that sends an oversized message");
        assert!(state.rooms.read().unwrap()[&id].chat.iter().all(|m| m.text.len() < WS_MAX_MESSAGE_BYTES));
    }

    // ---- Seats follow the profile cookie, with no token in the page ----

    /// A socket that presents only a cookie, as the page now does.
    async fn connect_with_cookie(addr: std::net::SocketAddr, id: &str, cookie: &str) -> Ws {
        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://{addr}/api/ws/{id}").into_client_request().unwrap();
        req.headers_mut().insert("cookie", cookie.parse().unwrap());
        tokio_tungstenite::connect_async(req).await.unwrap().0
    }

    /// Alice creates a 2-player room through the router; Bob joins it from a
    /// second browser. Returns the room id and both cookies.
    async fn cookie_room(state: &AppState) -> (String, String, String) {
        let (_, alice, created) =
            http_with_cookie(state, post_json("/api/game", r#"{"num_players":2,"player_name":"Alice"}"#)).await;
        let id = created["id"].as_str().unwrap().to_string();
        let (_, bob, _) = http_with_cookie(state, post_json(&format!("/api/game/{id}/join"), r#"{"name":"Bob"}"#)).await;
        (id, alice.unwrap(), bob.unwrap())
    }

    #[tokio::test]
    async fn ws_the_cookie_alone_says_which_seat_a_socket_holds() {
        let state = test_state().await;
        let (id, alice, bob) = cookie_room(&state).await;
        let addr = serve(&state).await;

        let mut bob_ws = connect_with_cookie(addr, &id, &bob).await;
        let msg = recv(&mut bob_ws).await;
        assert_eq!(msg["payload"]["you"], 1);
        assert!(hands_are_hidden(&msg["payload"]["game"], Some(1)), "Bob sees his own hand only");

        // And it acts as that seat: Bob renames himself.
        let mut alice_ws = connect_with_cookie(addr, &id, &alice).await;
        assert_eq!(recv(&mut alice_ws).await["payload"]["you"], 0);
        send(&mut bob_ws, serde_json::json!({ "type": "SetName", "payload": { "seat": 1, "name": "Robert" } })).await;
        assert_eq!(recv(&mut alice_ws).await["payload"]["game"]["players"][1]["name"], "Robert");

        // A browser with no seat here is nobody.
        let mut stranger = connect_with_cookie(addr, &id, &format!("{}=unknown", profiles::PROFILE_COOKIE)).await;
        assert!(recv(&mut stranger).await["payload"]["you"].is_null());
    }

    #[tokio::test]
    async fn http_a_returning_browser_learns_its_seat_and_rejoining_keeps_it() {
        let state = test_state().await;
        let (id, _, bob) = cookie_room(&state).await;

        let mut get = Request::get(format!("/api/game/{id}")).body(Body::empty()).unwrap();
        get.headers_mut().insert("cookie", bob.parse().unwrap());
        let (status, room) = http(&state, get).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(room["you"], 1, "the page learns it is already seated");
        assert!(hands_are_hidden(&room["game"], Some(1)));
        assert!(!room["game"]["players"][1]["hand"].as_array().unwrap().is_empty());

        // Joining again from the same browser returns the same seat - no second member.
        let (status, _, again) =
            http_with_cookie(&state, post_json_with_cookie(&format!("/api/game/{id}/join"), r#"{"name":"Bob"}"#, &bob)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(again["seat_index"], 1);
        assert_eq!(state.rooms.read().unwrap()[&id].members.len(), 2);
    }

    #[tokio::test]
    async fn http_push_subscriptions_are_owned_by_the_cookie() {
        let state = test_state().await;
        let (id, _, bob) = cookie_room(&state).await;
        let sub = r#"{"subscription":{"endpoint":"https://fcm.googleapis.com/fcm/send/abc","keys":{"p256dh":"BNcRdreALRFXTkOOUHK1EtK2wtaz5Ry4YfYCA_0QTpQtUbVlUls0VJXg7A8u-Ts1XbjhazAkj7I99e8QcYP7DkM","auth":"tBHItJI5svbpez7KI4CCXg"}}}"#;

        let (status, _) = http(&state, post_json(&format!("/api/game/{id}/push"), sub)).await;
        assert_eq!(status, StatusCode::FORBIDDEN, "no cookie, no seat, no subscription");

        let (status, _, _) = http_with_cookie(&state, post_json_with_cookie(&format!("/api/game/{id}/push"), sub, &bob)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let rooms = state.rooms.read().unwrap();
        let bob_token = &rooms[&id].members[1].token;
        assert!(rooms[&id].push_subs.contains_key(bob_token), "stored for Bob's member, found by his cookie");
    }

    #[tokio::test]
    async fn ws_an_old_pages_saved_token_still_works_and_links_the_cookie() {
        // A page from before this change still has a seat token saved. It may
        // use it once; that links its member to the cookie, after which the
        // cookie alone is enough.
        let state = test_state().await;
        let created = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 2, player_name: Some("Old".into()), daily: false }))
            .await
            .unwrap()
            .0;
        let (_, jar) = profiles::profile_for(&state.db, CookieJar::default(), None, new_token).await.unwrap();
        let cookie = format!("{}={}", profiles::PROFILE_COOKIE, jar.get(profiles::PROFILE_COOKIE).unwrap().value());
        let addr = serve(&state).await;

        use tokio_tungstenite::tungstenite::client::IntoClientRequest;
        let mut req = format!("ws://{addr}/api/ws/{}?token={}", created.id, created.token).into_client_request().unwrap();
        req.headers_mut().insert("cookie", cookie.parse().unwrap());
        let mut legacy = tokio_tungstenite::connect_async(req).await.unwrap().0;
        assert_eq!(recv(&mut legacy).await["payload"]["you"], 0);

        let mut cookie_only = connect_with_cookie(addr, &created.id, &cookie).await;
        assert_eq!(recv(&mut cookie_only).await["payload"]["you"], 0, "the cookie now holds the seat");
    }

    #[tokio::test]
    async fn my_stats_are_null_without_a_profile_and_mine_with_one() {
        let state = test_state().await;
        let (status, _, body) = http_with_cookie(&state, Request::get("/api/profile/stats").body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::OK);
        assert!(body.is_null(), "no profile yet: nothing to show");

        let (_, jar) = profiles::profile_for(&state.db, CookieJar::default(), Some("Ann"), new_token).await.unwrap();
        let cookie = format!("{}={}", profiles::PROFILE_COOKIE, jar.get(profiles::PROFILE_COOKIE).unwrap().value());
        let mut req = Request::get("/api/profile/stats").body(Body::empty()).unwrap();
        req.headers_mut().insert("cookie", cookie.parse().unwrap());
        let (status, _, body) = http_with_cookie(&state, req).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["name"], "Ann");
        assert_eq!(body["by_size"], serde_json::json!([]));
        assert_eq!(body["best_streak"], 0);
    }

    #[test]
    fn snapshots_hide_the_seed_and_rng() {
        let room = Room {
            id: "R".into(),
            members: Vec::new(),
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: HashMap::new(),
            daily: None,
        };
        for seat in [Some(0), None] {
            let view = redact_for(&snapshot(&room), seat);
            assert_ne!(view.game.seed, room.game.seed);
            assert_eq!(view.game.seed, deal_fingerprint(room.game.seed), "stable for the deal");
            assert!(view.game.seed < (1 << 53), "exact in JavaScript");
            assert_eq!(view.game.rng, GameRng::default());
            assert_eq!(view.replay_seed, None, "no replay seed while the game runs");
            let text = serde_json::to_string(&view).unwrap();
            assert!(!text.contains(&room.game.seed.to_string()), "the seed appears nowhere");
        }
        assert_ne!(deal_fingerprint(1), deal_fingerprint(2));

        let mut finished = room.clone();
        finished.game.status = GameStatus::Won;
        let view = redact_for(&snapshot(&finished), Some(0));
        assert_eq!(view.replay_seed, Some(room.game.seed.to_string()), "a finished game can be replayed");
    }

    #[tokio::test]
    async fn todays_challenge_deals_alike_and_keeps_its_seed_secret() {
        let state = test_state().await;
        let daily = |n| CreateGameRequest { num_players: n, player_name: None, daily: true };
        let a = create_game(State(state.clone()), Json(daily(1))).await.unwrap().0;
        let b = create_game(State(state.clone()), Json(daily(1))).await.unwrap().0;
        let plain = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 1, player_name: None, daily: false })).await.unwrap().0;
        let seed_of = |id: &str| state.rooms.read().unwrap()[id].game.seed;
        assert_eq!(seed_of(&a.id), seed_of(&b.id), "every table gets today's deal");
        assert_ne!(seed_of(&plain.id), seed_of(&a.id));
        assert_eq!(a.state.daily.as_deref(), Some(daily::today().as_str()));
        assert_eq!(plain.state.daily, None);

        // Finished: still no seed to give away, and no replay until tomorrow.
        let finished = {
            let mut rooms = state.rooms.write().unwrap();
            let room = rooms.get_mut(&a.id).unwrap();
            room.game.status = GameStatus::Won;
            redact_for(&snapshot(room), Some(0))
        };
        assert_eq!(finished.replay_seed, None);
        let (status, body) = http(&state, Request::get(format!("/api/game/{}/replay/{}", a.id, seed_of(&a.id))).body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::CONFLICT, "{body}");

        // A new deal in the room is an ordinary game.
        {
            let mut rooms = state.rooms.write().unwrap();
            let room = rooms.get_mut(&a.id).unwrap();
            deal_new_game(room, 1);
            assert_eq!(room.daily, None);
        }

        let (status, body) = http(&state, Request::get("/api/daily").body(Body::empty()).unwrap()).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["day"], daily::today());
        assert_eq!(body["boards"].as_array().unwrap().len(), 4);
        assert!(body["mine"].is_null(), "no profile, nothing of mine");
    }

    /// Records a room's finished (or, without its last row, unfinished) game.
    async fn record_game(state: &AppState, room: &str, seed: u64, rows: &[(String, String, i64)]) {
        sqlx::query("INSERT INTO games (id, state_json) VALUES (?1, '{}')").bind(room).execute(&state.db).await.unwrap();
        for (kind, json, version) in rows {
            sqlx::query("INSERT INTO game_history (game_id, action_type, action_json, seed, version) VALUES (?1, ?2, ?3, ?4, ?5)")
                .bind(room).bind(kind).bind(json).bind(seed as i64).bind(version).execute(&state.db).await.unwrap();
        }
    }

    async fn ask_for_review(state: &AppState, room: &str, seed: &str) -> (StatusCode, serde_json::Value) {
        http(state, Request::get(format!("/api/game/{room}/review/{seed}")).body(Body::empty()).unwrap()).await
    }

    #[tokio::test]
    async fn http_a_finished_game_is_reviewed_in_the_background() {
        let state = test_state().await;
        record_game(&state, "DONE01", 3, &test_support::careless_game(2, 3)).await;
        let (status, body) = ask_for_review(&state, "done01", "3").await;
        assert_eq!((status, body), (StatusCode::ACCEPTED, serde_json::json!({ "status": "working" })));

        let mut answer = (StatusCode::ACCEPTED, serde_json::Value::Null);
        for _ in 0..600 {
            answer = ask_for_review(&state, "DONE01", "3").await;
            if answer.0 != StatusCode::ACCEPTED {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let (status, body) = answer;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["status"], "ready");
        let worst = &body["worst"];
        assert!(worst["step"].as_u64().unwrap() > 0 && worst["player"].as_u64().unwrap() < 2, "{worst}");
        assert!(worst["made"]["chance"].as_u64().unwrap() < worst["other"]["chance"].as_u64().unwrap(), "{worst}");
        assert!(worst["made"]["kind"].is_string());
        let text = body.to_string();
        assert!(!text.contains("Renamed"), "a review holds seats, never names");
    }

    #[tokio::test]
    async fn http_only_finished_recorded_games_get_a_review() {
        let state = test_state().await;
        let rows = test_support::careless_game(1, 3);
        record_game(&state, "PLAY01", 3, &rows[..rows.len() - 1]).await;
        assert_eq!(ask_for_review(&state, "PLAY01", "3").await.0, StatusCode::CONFLICT, "still being played");
        assert_eq!(ask_for_review(&state, "PLAY01", "4").await.0, StatusCode::NOT_FOUND);
        assert_eq!(ask_for_review(&state, "PLAY01", "x").await.0, StatusCode::BAD_REQUEST);
        assert_eq!(state.reviews.job("PLAY01", 3), None, "nothing was started");

        // Today's challenge would give away the deal, finished or not.
        let deal = daily::seed_for(&state.db, &daily::today(), 1).await.unwrap();
        record_game(&state, "DAILY1", deal.seed, &rows).await;
        assert_eq!(ask_for_review(&state, "DAILY1", &deal.seed.to_string()).await.0, StatusCode::CONFLICT);
        assert_eq!(state.reviews.job("DAILY1", deal.seed), None);
    }

    #[tokio::test]
    async fn an_older_build_starts_on_a_database_a_newer_one_migrated() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        run_migrations(&pool).await.unwrap();
        // A migration from a newer build that this one doesn't have.
        sqlx::query(
            "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) \
             VALUES (99991231000000, 'from a newer build', 1, X'00', 0)",
        )
        .execute(&pool)
        .await
        .unwrap();
        // sqlx's default refuses to start; the server's own run doesn't.
        assert!(sqlx::migrate!("./migrations").run(&pool).await.is_err(), "the default would keep the site down");
        run_migrations(&pool).await.expect("a rollback starts");
        run_migrations(&pool).await.expect("and again: safe to run twice");
    }

    #[tokio::test]
    async fn a_daily_deal_drawn_under_older_rules_is_dealt_under_them() {
        let state = test_state().await;
        // Today's solo row predates version 5, and its seed opens with no
        // Diamond under version 4, so dealing it under today's rules would show.
        let seed = test_support::solo_seed_without_v4_diamond();
        sqlx::query("INSERT INTO daily_seeds (day, player_count, seed, rules_version) VALUES (?1, 1, ?2, 4)")
            .bind(daily::today())
            .bind(seed as i64)
            .execute(&state.db)
            .await
            .unwrap();
        let created = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 1, player_name: None, daily: true }))
            .await
            .unwrap()
            .0;
        let rooms = state.rooms.read().unwrap();
        let game = &rooms[&created.id].game;
        assert_eq!(game.seed, seed);
        assert_eq!(game.version, 4);
        assert_eq!(game.players[0].hand, GameState::new_with_seed_under(seed, 1, 4).players[0].hand);
        assert!(!test_support::opens_with_diamond(game), "the old deal, not today's");
    }

    #[tokio::test]
    async fn a_daily_deal_this_build_cannot_deal_is_a_clean_error() {
        let state = test_state().await;
        // Written by a newer build, then rolled back to this one.
        sqlx::query("INSERT INTO daily_seeds (day, player_count, seed, rules_version) VALUES (?1, 1, 7, ?2)")
            .bind(daily::today())
            .bind(king_killer_core::RULES_VERSION + 1)
            .execute(&state.db)
            .await
            .unwrap();
        let err = create_game(State(state.clone()), Json(CreateGameRequest { num_players: 1, player_name: None, daily: true }))
            .await
            .unwrap_err();
        assert_eq!(err.0, axum::http::StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(err.1.0.message, "Today's challenge is unavailable right now");
        assert!(state.rooms.read().unwrap().is_empty(), "no room is left behind");
    }

    // ---- Linking another device with a one-time code ----

    fn post_empty_with_cookie(uri: &str, cookie: Option<&str>) -> Request<Body> {
        let mut req = post_json(uri, "{}");
        if let Some(cookie) = cookie {
            req.headers_mut().insert("cookie", cookie.parse().unwrap());
        }
        req
    }

    async fn link_code(state: &AppState, cookie: &str) -> String {
        let (status, _, body) = http_with_cookie(state, post_empty_with_cookie("/api/profile/link-code", Some(cookie))).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["expires_in_minutes"], 10);
        body["code"].as_str().unwrap().to_string()
    }

    async fn redeem(state: &AppState, code: &str, cookie: Option<&str>) -> (StatusCode, Option<String>, serde_json::Value) {
        let mut req = post_json("/api/profile/link", &serde_json::json!({ "code": code }).to_string());
        if let Some(cookie) = cookie {
            req.headers_mut().insert("cookie", cookie.parse().unwrap());
        }
        http_with_cookie(state, req).await
    }

    #[test]
    fn link_codes_are_readable_and_forgiving_to_type() {
        let code = profiles::new_link_code();
        assert_eq!(code.len(), 9);
        assert_eq!(&code[4..5], "-");
        assert!(code.chars().all(|c| c == '-' || "ABCDEFGHJKMNPQRSTUVWXYZ23456789".contains(c)), "{code}");
        let canonical = profiles::normalize_link_code(&code).unwrap();
        assert_eq!(profiles::normalize_link_code(&code.to_lowercase()), Some(canonical.clone()));
        assert_eq!(profiles::normalize_link_code(&format!(" {} ", canonical.replace("", " "))), Some(canonical.clone()));
        assert_eq!(profiles::normalize_link_code("ABCD-EFG"), None, "too short");
        assert_eq!(profiles::normalize_link_code("ABCD-EFG0"), None, "0 is never in a code");
    }

    #[tokio::test]
    async fn http_a_code_puts_a_second_device_on_the_same_profile_and_seat() {
        let state = test_state().await;
        let (_, phone, created) =
            http_with_cookie(&state, post_json("/api/game", r#"{"num_players":2,"player_name":"Alice"}"#)).await;
        let phone = phone.unwrap();
        let id = created["id"].as_str().unwrap().to_string();

        let code = link_code(&state, &phone).await;
        let (status, laptop, body) = redeem(&state, &code.to_lowercase(), None).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert_eq!(body["name"], "Alice", "the laptop is told whose profile it now uses");
        let laptop = laptop.expect("the laptop gets a cookie of its own");
        assert_ne!(laptop, phone, "each device has its own secret");

        // The laptop now holds Alice's seat.
        let mut get = Request::get(format!("/api/game/{id}")).body(Body::empty()).unwrap();
        get.headers_mut().insert("cookie", laptop.parse().unwrap());
        let (_, room) = http(&state, get).await;
        assert_eq!(room["you"], 0);
        // And the phone still does.
        let mut get = Request::get(format!("/api/game/{id}")).body(Body::empty()).unwrap();
        get.headers_mut().insert("cookie", phone.parse().unwrap());
        assert_eq!(http(&state, get).await.1["you"], 0);
        // Only a hash of the laptop's secret is stored.
        let (hash,): (String,) = sqlx::query_as("SELECT secret_hash FROM player_devices").fetch_one(&state.db).await.unwrap();
        assert!(!laptop.contains(&hash));
    }

    #[tokio::test]
    async fn http_a_code_works_once_and_a_new_one_replaces_the_old() {
        let state = test_state().await;
        let (_, phone, _) = http_with_cookie(&state, post_json("/api/game", r#"{"num_players":1}"#)).await;
        let phone = phone.unwrap();

        let first = link_code(&state, &phone).await;
        let second = link_code(&state, &phone).await;
        assert_eq!(redeem(&state, &first, None).await.0, StatusCode::BAD_REQUEST, "replaced by the second");
        assert_eq!(redeem(&state, &second, None).await.0, StatusCode::OK);
        let (status, cookie, body) = redeem(&state, &second, None).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "used up");
        assert!(cookie.is_none(), "a failed code sets no cookie");
        assert!(body["message"].as_str().unwrap().contains("10 minutes"));
    }

    #[tokio::test]
    async fn http_an_expired_or_made_up_code_is_refused() {
        let state = test_state().await;
        let (_, phone, _) = http_with_cookie(&state, post_json("/api/game", r#"{"num_players":1}"#)).await;
        let code = link_code(&state, &phone.unwrap()).await;
        sqlx::query("UPDATE link_codes SET expires_at = datetime('now', '-1 minute')").execute(&state.db).await.unwrap();
        assert_eq!(redeem(&state, &code, None).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(redeem(&state, "AAAA-AAAA", None).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(redeem(&state, "not a code", None).await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn http_a_device_with_no_profile_cannot_make_a_code() {
        let state = test_state().await;
        let (status, _, body) = http_with_cookie(&state, post_empty_with_cookie("/api/profile/link-code", None)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert!(body["message"].as_str().unwrap().contains("create or join a game first"));
    }

    #[tokio::test]
    async fn http_linking_moves_the_devices_own_seats_to_the_profile() {
        // The laptop was already playing in a room under its own profile;
        // after linking it keeps that seat, now under Alice's profile.
        let state = test_state().await;
        let (_, phone, _) = http_with_cookie(&state, post_json("/api/game", r#"{"num_players":1,"player_name":"Alice"}"#)).await;
        let (_, laptop, laptops_game) =
            http_with_cookie(&state, post_json("/api/game", r#"{"num_players":1,"player_name":"Laptop"}"#)).await;
        let laptop_room = laptops_game["id"].as_str().unwrap().to_string();

        let code = link_code(&state, &phone.unwrap()).await;
        let (status, new_laptop, _) = redeem(&state, &code, laptop.as_deref()).await;
        assert_eq!(status, StatusCode::OK);

        let mut get = Request::get(format!("/api/game/{laptop_room}")).body(Body::empty()).unwrap();
        get.headers_mut().insert("cookie", new_laptop.unwrap().parse().unwrap());
        assert_eq!(http(&state, get).await.1["you"], 0, "the laptop still holds its seat");
        let alice: (i64,) = sqlx::query_as("SELECT id FROM players WHERE name = 'Alice'").fetch_one(&state.db).await.unwrap();
        assert!(state.rooms.read().unwrap()[&laptop_room].profiles.values().all(|&p| p == alice.0), "now Alice's");
    }

    #[tokio::test]
    async fn entering_codes_is_rate_limited() {
        let state = test_state().await;
        let guess = || {
            let mut req = post_json("/api/profile/link", r#"{"code":"AAAA-AAAA"}"#);
            req.headers_mut().insert("fly-client-ip", "203.0.113.50".parse().unwrap());
            req
        };
        for _ in 0..10 {
            assert_eq!(raw(api_router(state.clone()), guess()).await.status(), StatusCode::BAD_REQUEST);
        }
        assert_eq!(raw(api_router(state.clone()), guess()).await.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}
