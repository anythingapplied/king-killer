//! Game reviews: the play of the game and the worst move of a finished game.
//!
//! `king_killer_core::review` does the judging; this module runs it in the
//! background, keeps the answer in `game_reviews`, and shapes it for the page.
//! The page asks `GET /api/game/{id}/review/{seed}`, gets `202` while the
//! review is being made, and asks again until it is `ready`.
//!
//! Reviews are made one at a time, on a thread of their own that gives way to
//! everything else: the live server has a small share of one processor, and a
//! table still playing comes first. Only a finished, recorded game can
//! start one, and each is made once, so asking repeatedly costs nothing. If
//! the server stops halfway, the next request simply starts it again.
//!
//! # Changes
//!
//! * 2026-12-23: Created.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use king_killer_core::Card;
use king_killer_core::bot::Move;
use king_killer_core::review::{self, Outcome, REVIEW_METHOD, Verdict};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;
use tokio::sync::Semaphore;

use crate::replay::{self, Frame};

/// Most reviews waiting or running at once. Far more than friends finish at
/// the same time; past it, the page is told to try later.
const MAX_WAITING: usize = 20;

/// What the page is sent.
#[derive(Debug, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum ReviewResponse {
    /// Being made: ask again shortly.
    Working,
    Ready(Box<GameReview>),
}

/// Either is `null` when no move stood out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GameReview {
    pub best: Option<JudgedMove>,
    pub worst: Option<JudgedMove>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct JudgedMove {
    /// The replay step that shows it.
    pub step: usize,
    /// The seat that made it; the page has the names.
    pub player: usize,
    pub made: MoveMade,
    /// The best thing that player could have done instead.
    pub other: MoveMade,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoveMade {
    pub kind: MoveKind,
    /// The cards played or discarded; empty for the other kinds.
    pub cards: Vec<Card>,
    /// For `next_player`: the seat chosen.
    pub next_player: Option<usize>,
    /// The table's chance of winning after it, in percent.
    pub chance: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MoveKind {
    Play,
    Yield,
    Discard,
    NextPlayer,
    SoloJester,
}

impl From<Outcome> for MoveMade {
    fn from(outcome: Outcome) -> Self {
        let (kind, next_player) = match outcome.action {
            Move::Play(_) => (MoveKind::Play, None),
            Move::Yield => (MoveKind::Yield, None),
            Move::Discard(_) => (MoveKind::Discard, None),
            Move::NextPlayer(seat) => (MoveKind::NextPlayer, Some(seat)),
            Move::SoloJester => (MoveKind::SoloJester, None),
        };
        MoveMade { kind, cards: outcome.cards, next_player, chance: (outcome.chance * 100.0).round() as u32 }
    }
}

/// Reviews a replay. Solid work for a second or more: never call it from a
/// request.
fn review_frames(frames: &[Frame]) -> Result<GameReview, String> {
    let deal = frames.first().ok_or("the replay is empty")?;
    let (steps, moves): (Vec<usize>, Vec<Move>) = replay::moves_that_stood(frames).into_iter().unzip();
    let judged = |verdict: Verdict| JudgedMove {
        step: steps[verdict.index],
        player: verdict.player,
        made: verdict.made.into(),
        other: verdict.other.into(),
    };
    let found = review::review(&deal.game, &moves)?;
    Ok(GameReview { best: found.best.map(judged), worst: found.worst.map(judged) })
}

/// The review already made for a game, if there is one made the current way.
pub async fn stored(db: &SqlitePool, game_id: &str, seed: u64) -> Result<Option<GameReview>, sqlx::Error> {
    let row: Option<(String,)> =
        sqlx::query_as("SELECT review_json FROM game_reviews WHERE game_id = ?1 AND seed = ?2 AND method = ?3")
            .bind(game_id)
            .bind(seed as i64)
            .bind(i64::from(REVIEW_METHOD))
            .fetch_optional(db)
            .await?;
    Ok(row.and_then(|(json,)| match serde_json::from_str(&json) {
        Ok(review) => Some(review),
        Err(error) => {
            tracing::error!(room_id = %game_id, "a stored review can't be read, so it will be made again: {error}");
            None
        }
    }))
}

async fn save(db: &SqlitePool, game_id: &str, seed: u64, review: &GameReview) -> Result<(), String> {
    let json = serde_json::to_string(review).map_err(|error| error.to_string())?;
    sqlx::query(
        "INSERT INTO game_reviews (game_id, seed, method, review_json) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (game_id, seed) DO UPDATE SET method = excluded.method, review_json = excluded.review_json, \
         created_at = CURRENT_TIMESTAMP",
    )
    .bind(game_id)
    .bind(seed as i64)
    .bind(i64::from(REVIEW_METHOD))
    .bind(json)
    .execute(db)
    .await
    .map(|_| ())
    .map_err(|error| error.to_string())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Job {
    Working,
    /// Tried and failed (the log says why). Not tried again until the server
    /// restarts, so a page that keeps asking can't keep it busy.
    Failed,
}

/// The reviews being made now.
pub struct Reviews {
    jobs: Mutex<HashMap<(String, u64), Job>>,
    /// One at a time: the server has one small processor to share with play.
    turn: Semaphore,
}

impl Default for Reviews {
    fn default() -> Self {
        Reviews { jobs: Mutex::default(), turn: Semaphore::new(1) }
    }
}

impl Reviews {
    fn jobs(&self) -> MutexGuard<'_, HashMap<(String, u64), Job>> {
        self.jobs.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// How a game's review is coming along; `None` if none was started.
    pub fn job(&self, game_id: &str, seed: u64) -> Option<Job> {
        self.jobs().get(&(game_id.to_string(), seed)).copied()
    }

    /// Starts reviewing a finished game in the background, unless that is
    /// under way. Returns whether it was accepted (`false`: too many waiting).
    pub fn start(self: &Arc<Self>, db: SqlitePool, game_id: String, seed: u64, frames: Vec<Frame>) -> bool {
        let key = (game_id, seed);
        {
            let mut jobs = self.jobs();
            if jobs.contains_key(&key) {
                return true;
            }
            if jobs.values().filter(|job| **job == Job::Working).count() >= MAX_WAITING {
                return false;
            }
            jobs.insert(key.clone(), Job::Working);
        }
        let reviews = Arc::clone(self);
        tokio::spawn(async move {
            let outcome = reviews.make(&db, &key.0, seed, frames).await;
            let mut jobs = reviews.jobs();
            match outcome {
                Ok(()) => {
                    jobs.remove(&key);
                }
                Err(error) => {
                    tracing::error!(room_id = %key.0, "could not review a game: {error}");
                    jobs.insert(key, Job::Failed);
                }
            }
        });
        true
    }

    /// Waits its turn, reviews the game and stores the answer.
    async fn make(&self, db: &SqlitePool, game_id: &str, seed: u64, frames: Vec<Frame>) -> Result<(), String> {
        let _turn = self.turn.acquire().await.map_err(|error| error.to_string())?;
        let started = std::time::Instant::now();
        // Always ends: the work is a fixed number of playouts per move.
        let review = on_a_quiet_thread(move || review_frames(&frames)).await??;
        tracing::info!(room_id = %game_id, "reviewed a game in {:.1?}", started.elapsed());
        save(db, game_id, seed, &review).await
    }
}

/// Runs solid work on a thread of its own at the lowest priority. Its own,
/// because a thread that lowers its priority can't raise it again, and tokio
/// reuses the ones `spawn_blocking` lends.
async fn on_a_quiet_thread<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    let (done, answer) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("review".into())
        .spawn(move || {
            give_way_to_play();
            // Nobody listening means the server is stopping.
            let _ = done.send(work());
        })
        .map_err(|error| format!("could not start a thread: {error}"))?;
    answer.await.map_err(|_| "the work stopped early".to_string())
}

/// Gives the calling thread the lowest priority. Linux only (the live server);
/// elsewhere the review simply runs as usual.
#[cfg(target_os = "linux")]
fn give_way_to_play() {
    // SAFETY: `nice` takes a number and touches no memory of ours. On Linux it
    // changes only the calling thread.
    if unsafe { libc::nice(19) } == -1 {
        tracing::warn!("could not lower a review's priority: {}", std::io::Error::last_os_error());
    }
}

#[cfg(not(target_os = "linux"))]
fn give_way_to_play() {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::replay::Replay;
    use crate::test_support::{careless_game, test_db};
    use std::time::Duration;

    fn frames(players: u32, seed: u64) -> Vec<Frame> {
        let Replay::Ready(frames) = replay::build(careless_game(players, seed)) else { panic!("no replay") };
        frames
    }

    async fn wait_for(db: &SqlitePool, game_id: &str, seed: u64) -> GameReview {
        for _ in 0..600 {
            if let Some(review) = stored(db, game_id, seed).await.unwrap() {
                return review;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("no review after a minute");
    }

    #[test]
    fn a_review_points_at_the_replay_step_that_shows_the_move() {
        // The careless player takes moves back, so steps and moves differ.
        for (players, seed) in [(1, 1), (2, 2), (4, 4)] {
            let frames = frames(players, seed);
            let review = review_frames(&frames).unwrap();
            let worst = review.worst.as_ref().expect("a careless player makes a clear mistake");
            assert!(worst.made.chance < worst.other.chance);
            for judged in review.best.iter().chain(&review.worst) {
                let before = &frames[judged.step - 1].game;
                assert_eq!(judged.player, before.current_player_index, "{players}p");
                let action = match judged.made.kind {
                    MoveKind::Play => "play_cards",
                    MoveKind::Yield => "yield",
                    MoveKind::Discard => "discard_cards",
                    MoveKind::NextPlayer => "choose_next_player",
                    MoveKind::SoloJester => "use_solo_jester",
                };
                assert_eq!(frames[judged.step].action, action, "{players}p step {}", judged.step);
                let hand = &before.players[judged.player].hand;
                assert!(judged.made.cards.iter().chain(&judged.other.cards).all(|card| hand.contains(card)));
            }
        }
    }

    #[tokio::test]
    async fn a_review_is_made_once_and_kept() {
        let db = test_db().await;
        sqlx::query("INSERT INTO games (id, state_json) VALUES ('R1', '{}')").execute(&db).await.unwrap();
        let reviews = Arc::new(Reviews::default());
        assert_eq!(stored(&db, "R1", 5).await.unwrap(), None);
        assert_eq!(reviews.job("R1", 5), None);

        let frames = frames(1, 5);
        assert!(reviews.start(db.clone(), "R1".into(), 5, frames.clone()));
        assert_eq!(reviews.job("R1", 5), Some(Job::Working));
        assert!(reviews.start(db.clone(), "R1".into(), 5, frames.clone()), "asking again joins the one under way");
        let made = wait_for(&db, "R1", 5).await;
        assert_eq!(made, review_frames(&frames).unwrap());

        // Stored by an older method: made again, and replaced.
        sqlx::query("UPDATE game_reviews SET method = 0, review_json = '{}'").execute(&db).await.unwrap();
        assert_eq!(stored(&db, "R1", 5).await.unwrap(), None);
        save(&db, "R1", 5, &made).await.unwrap();
        assert_eq!(stored(&db, "R1", 5).await.unwrap(), Some(made));
        let (rows,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM game_reviews").fetch_one(&db).await.unwrap();
        assert_eq!(rows, 1);
    }

    #[tokio::test]
    async fn a_failed_review_is_not_tried_over_and_over() {
        let db = test_db().await;
        let reviews = Arc::new(Reviews::default());
        assert!(reviews.start(db.clone(), "GONE".into(), 1, Vec::new()));
        for _ in 0..100 {
            if reviews.job("GONE", 1) == Some(Job::Failed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(reviews.job("GONE", 1), Some(Job::Failed));
        assert!(reviews.start(db, "GONE".into(), 1, Vec::new()));
        assert_eq!(reviews.job("GONE", 1), Some(Job::Failed), "still failed: it wasn't started again");
    }

    #[tokio::test]
    async fn work_that_panics_is_an_error_not_a_wait_forever() {
        let outcome: Result<(), String> = on_a_quiet_thread(|| panic!("on purpose, for the test")).await;
        assert_eq!(outcome, Err("the work stopped early".to_string()));
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_review_has_the_lowest_priority_and_the_rest_keep_theirs() {
        // The 19th field of the thread's stat line, counting from the state
        // (the 3rd) because a thread's name may hold spaces.
        fn niceness() -> i32 {
            let stat = std::fs::read_to_string("/proc/thread-self/stat").unwrap();
            stat.rsplit(')').next().unwrap().split_whitespace().nth(16).unwrap().parse().unwrap()
        }
        let before = niceness();
        assert_eq!(on_a_quiet_thread(niceness).await, Ok(19));
        assert_eq!(niceness(), before);
    }

    #[tokio::test]
    async fn too_many_waiting_reviews_are_refused() {
        let reviews = Arc::new(Reviews::default());
        for seed in 0..MAX_WAITING as u64 {
            reviews.jobs().insert(("BUSY".into(), seed), Job::Working);
        }
        assert!(!reviews.start(test_db().await, "R1".into(), 1, Vec::new()));
        assert!(reviews.start(test_db().await, "BUSY".into(), 0, Vec::new()), "one under way is still joined");
    }
}
