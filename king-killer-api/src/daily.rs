//! The daily challenge: each UTC day has one deal per table size, the same
//! for every table that plays it.
//!
//! * **The deal.** Drawn at random by the server the first time a size is
//!   asked for on a day (`daily_seeds`), so nobody can work it out from the
//!   source code. While the day runs, nothing reveals it: snapshots never
//!   carry a seed, a finished daily room gives no `replay_seed`, and its
//!   replay stays closed until the next day (`hidden_today`).
//! * **First finish counts.** A game is scored only if nobody at the table
//!   has a scored result for that day and size yet; a later game of the same
//!   deal plays normally but isn't scored. The `UNIQUE` on
//!   `daily_result_players (day, player_count, player_id)` enforces it.
//! * **Ranking.** Per table size: wins first, then fewest turns (plays and
//!   yields that stood - undone ones don't count), then who finished first.
//! * **Streak.** Days in a row with a scored challenge, at any size, up to
//!   today (or yesterday, so it isn't lost before today's is played).
//!
//! Times are UTC.
//!
//! # Changes
//!
//! * 2026-12-07: Created.
//! * 2026-12-08: Each deal keeps the rules version it was first drawn under
//!   (`daily_seeds.rules_version`), so a rules change never alters a deal
//!   already in play that day.
//! * 2026-12-14: `DailyDeal` carries its table size, and a stored rules
//!   version the engine can't deal is an error rather than a panic (review
//!   of #38).

use std::collections::HashMap;

use king_killer_core::{GameState, GameStatus, OLDEST_DEALABLE_VERSION, RULES_VERSION};
use serde::Serialize;
use sqlx::SqlitePool;

use crate::{profiles, replay};

/// Rows per board.
pub const BOARD_SIZE: usize = 10;

/// Today's date, UTC, as `YYYY-MM-DD`.
pub fn today() -> String {
    time::OffsetDateTime::now_utc().date().to_string()
}

/// One day's deal for one table size. Built only by [`seed_for`], which
/// checks the rules version, so [`DailyDeal::deal`] can't panic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DailyDeal {
    pub seed: u64,
    /// The table size it was drawn for: a deal is dealt only at its own size.
    pub player_count: u32,
    /// The rules version it was first drawn under, and is dealt under all day.
    pub rules_version: u32,
}

impl DailyDeal {
    /// The starting state, dealt at its own size as its rules version deals.
    pub fn deal(self) -> GameState {
        GameState::new_with_seed_under(self.seed, self.player_count, self.rules_version)
    }
}

/// `day`'s deal for `player_count` players, drawn (under today's rules) the
/// first time it's asked for. A stored rules version this build can't deal -
/// a row written by a newer build, say, before a rollback - is an error, so
/// the caller can answer cleanly instead of panicking in the deal.
pub async fn seed_for(db: &SqlitePool, day: &str, player_count: u32) -> Result<DailyDeal, sqlx::Error> {
    let fresh: u64 = rand::random();
    // OR IGNORE: if two tables ask at once, the first draw wins for both.
    sqlx::query("INSERT OR IGNORE INTO daily_seeds (day, player_count, seed, rules_version) VALUES (?1, ?2, ?3, ?4)")
        .bind(day)
        .bind(player_count)
        .bind(fresh as i64)
        .bind(RULES_VERSION)
        .execute(db)
        .await?;
    let (seed, rules_version): (i64, i64) =
        sqlx::query_as("SELECT seed, rules_version FROM daily_seeds WHERE day = ?1 AND player_count = ?2")
            .bind(day)
            .bind(player_count)
            .fetch_one(db)
            .await?;
    let rules_version = u32::try_from(rules_version)
        .ok()
        .filter(|version| (OLDEST_DEALABLE_VERSION..=RULES_VERSION).contains(version))
        .ok_or_else(|| {
            sqlx::Error::Decode(
                format!(
                    "daily deal {day}/{player_count} has rules version {rules_version}; this build deals {OLDEST_DEALABLE_VERSION} to {RULES_VERSION}"
                )
                .into(),
            )
        })?;
    Ok(DailyDeal { seed: seed as u64, player_count, rules_version })
}

/// Whether `seed` is one of today's challenge deals, which must stay secret
/// (its replay shows the whole deck) until the day is over.
pub async fn hidden_today(db: &SqlitePool, seed: u64) -> Result<bool, sqlx::Error> {
    let (hidden,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM daily_seeds WHERE seed = ?1 AND day = ?2)")
        .bind(seed as i64)
        .bind(today())
        .fetch_one(db)
        .await?;
    Ok(hidden)
}

/// Scores a finished game of `day`'s deal, if it is that deal and it's the
/// first finish for everyone at the table. `seats[i]` is seat `i`'s profile.
/// Returns whether it was scored.
pub async fn record(
    db: &SqlitePool,
    day: &str,
    game_id: &str,
    game: &GameState,
    seats: &[Option<i64>],
) -> Result<bool, sqlx::Error> {
    let won = match game.status {
        GameStatus::Won => true,
        GameStatus::Lost(_) => false,
        GameStatus::InProgress => return Ok(false),
    };
    let player_count = game.players.len() as i64;
    let stored: Option<(i64,)> = sqlx::query_as("SELECT seed FROM daily_seeds WHERE day = ?1 AND player_count = ?2")
        .bind(day)
        .bind(player_count)
        .fetch_optional(db)
        .await?;
    if stored.map(|(seed,)| seed as u64) != Some(game.seed) {
        return Ok(false);
    }
    // Every seat a different, known person - a team, as the leaderboard means it.
    if profiles::team_key(seats).is_none() {
        return Ok(false);
    }
    let players: Vec<i64> = seats.iter().flatten().copied().collect();
    let turns = match replay::load(db, game_id, game.seed).await? {
        replay::Replay::Ready(frames) => replay::turns(&frames),
        _ => return Ok(false), // no starting state recorded: can't count turns
    };

    let mut tx = db.begin().await?;
    for player in &players {
        let (taken,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM daily_result_players WHERE day = ?1 AND player_count = ?2 AND player_id = ?3)",
        )
        .bind(day)
        .bind(player_count)
        .bind(player)
        .fetch_one(&mut *tx)
        .await?;
        if taken {
            tx.commit().await?;
            return Ok(false);
        }
    }
    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO daily_results (day, player_count, game_id, won, turns) VALUES (?1, ?2, ?3, ?4, ?5)",
    )
    .bind(day)
    .bind(player_count)
    .bind(game_id)
    .bind(won)
    .bind(turns as i64)
    .execute(&mut *tx)
    .await?;
    if inserted.rows_affected() == 0 {
        tx.commit().await?;
        return Ok(false);
    }
    let result_id = inserted.last_insert_rowid();
    for (seat, player) in seats.iter().enumerate() {
        if let Some(player) = player {
            sqlx::query(
                "INSERT INTO daily_result_players (result_id, player_id, day, player_count, seat) VALUES (?1, ?2, ?3, ?4, ?5)",
            )
            .bind(result_id)
            .bind(player)
            .bind(day)
            .bind(player_count)
            .bind(seat as i64)
            .execute(&mut *tx)
            .await?;
        }
    }
    tx.commit().await?;
    Ok(true)
}

/// One scored table on a day's board.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Entry {
    /// By seat.
    pub names: Vec<String>,
    pub won: bool,
    pub turns: i64,
}

/// A day's board for one table size, best first.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Board {
    pub player_count: i64,
    pub entries: Vec<Entry>,
}

/// The day's boards for 1 to 4 players.
pub async fn boards(db: &SqlitePool, day: &str) -> Result<Vec<Board>, sqlx::Error> {
    let rows: Vec<(i64, i64, bool, i64, String)> = sqlx::query_as(
        "SELECT r.id, r.player_count, r.won, r.turns, p.name FROM daily_results r \
         JOIN daily_result_players dp ON dp.result_id = r.id JOIN players p ON p.id = dp.player_id \
         WHERE r.day = ?1 ORDER BY r.won DESC, r.turns, r.finished_at, r.id, dp.seat",
    )
    .bind(day)
    .fetch_all(db)
    .await?;
    let mut order: Vec<(i64, i64)> = Vec::new();
    let mut entries: HashMap<i64, Entry> = HashMap::new();
    for (id, player_count, won, turns, name) in rows {
        if !entries.contains_key(&id) {
            order.push((id, player_count));
        }
        entries.entry(id).or_insert_with(|| Entry { names: Vec::new(), won, turns }).names.push(profiles::display_name(&name));
    }
    Ok((1..=4)
        .map(|player_count| Board {
            player_count,
            entries: order
                .iter()
                .filter(|(_, size)| *size == player_count)
                .take(BOARD_SIZE)
                .filter_map(|(id, _)| entries.get(id).cloned())
                .collect(),
        })
        .collect())
}

/// How one player did at one table size on a day.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Played {
    pub player_count: i64,
    pub won: bool,
    pub turns: i64,
}

/// A player's challenge so far: what they've played today and their streak.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct Mine {
    pub played: Vec<Played>,
    pub streak: i64,
}

pub async fn mine(db: &SqlitePool, player_id: i64, day: &str) -> Result<Mine, sqlx::Error> {
    let played = sqlx::query_as::<_, (i64, bool, i64)>(
        "SELECT r.player_count, r.won, r.turns FROM daily_results r JOIN daily_result_players dp ON dp.result_id = r.id \
         WHERE dp.player_id = ?1 AND r.day = ?2 ORDER BY r.player_count",
    )
    .bind(player_id)
    .bind(day)
    .fetch_all(db)
    .await?
    .into_iter()
    .map(|(player_count, won, turns)| Played { player_count, won, turns })
    .collect();
    let days: Vec<(String,)> =
        sqlx::query_as("SELECT DISTINCT day FROM daily_result_players WHERE player_id = ?1 ORDER BY day DESC")
            .bind(player_id)
            .fetch_all(db)
            .await?;
    let days: Vec<String> = days.into_iter().map(|(d,)| d).collect();
    Ok(Mine { played, streak: streak(&days, day) })
}

/// `YYYY-MM-DD` as a date; `None` for anything else.
fn parse_day(text: &str) -> Option<time::Date> {
    let mut parts = text.splitn(3, '-').map(|p| p.parse::<i32>().ok());
    let (year, month, day) = (parts.next()??, parts.next()??, parts.next()??);
    let month = time::Month::try_from(u8::try_from(month).ok()?).ok()?;
    time::Date::from_calendar_date(year, month, u8::try_from(day).ok()?).ok()
}

/// Days in a row ending today or yesterday, given the days played, newest first.
pub fn streak(days_newest_first: &[String], today: &str) -> i64 {
    let Some(today) = parse_day(today) else { return 0 };
    let parsed: Vec<time::Date> = days_newest_first.iter().filter_map(|d| parse_day(d)).collect();
    let mut expected = match parsed.first() {
        Some(&first) if first == today => today,
        Some(&first) if Some(first) == today.previous_day() => first,
        _ => return 0,
    };
    let mut count = 0;
    for day in parsed {
        if day != expected {
            break;
        }
        count += 1;
        match expected.previous_day() {
            Some(previous) => expected = previous,
            None => break,
        }
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    fn days(list: &[&str]) -> Vec<String> {
        list.iter().map(|d| d.to_string()).collect()
    }

    #[test]
    fn a_streak_counts_days_in_a_row_up_to_today_or_yesterday() {
        assert_eq!(streak(&days(&["2026-12-07", "2026-12-06", "2026-12-04"]), "2026-12-07"), 2);
        assert_eq!(streak(&days(&["2026-12-06", "2026-12-05"]), "2026-12-07"), 2, "today not played yet");
        assert_eq!(streak(&days(&["2026-12-05"]), "2026-12-07"), 0, "missed yesterday");
        assert_eq!(streak(&days(&["2026-12-01", "2026-11-30"]), "2026-12-02"), 2, "across a month end");
        assert_eq!(streak(&[], "2026-12-07"), 0);
    }

    use crate::{apply_action, record_deal, record_history, GameAction, Room};
    use king_killer_core::TurnPhase;

    async fn db() -> SqlitePool {
        let pool = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        for (id, name) in [(1, "Ann"), (2, "Bob"), (3, "Cy")] {
            sqlx::query("INSERT INTO players (id, secret_hash, name) VALUES (?1, ?2, ?3)").bind(id).bind(name).bind(name).execute(&pool).await.unwrap();
        }
        pool
    }

    /// Plays `deal` to the end in room `id` with a simple, repeatable player,
    /// recording history as the server does. Dealt the way `create_game`
    /// deals it, under its own rules version.
    async fn play(db: &SqlitePool, id: &str, deal: DailyDeal) -> GameState {
        let game = deal.deal();
        // History rows need their room (a foreign key), as on the server.
        sqlx::query("INSERT INTO games (id, state_json) VALUES (?1, '{}')").bind(id).execute(db).await.unwrap();
        record_deal(db, id, &game).await;
        let mut room = Room {
            id: id.into(),
            members: Vec::new(),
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
        for _ in 0..2000 {
            if room.game.status != GameStatus::InProgress {
                break;
            }
            let me = room.game.current_player_index;
            let hand = room.game.players[me].hand.len();
            let action = match room.game.phase {
                TurnPhase::AwaitingDiscard { .. } => GameAction::DiscardCards { indices: (0..hand).collect() },
                TurnPhase::AwaitingNextPlayer => GameAction::ChooseNextPlayer { index: me },
                TurnPhase::AwaitingPlay if hand == 0 && room.game.solo_jesters > 0 => GameAction::UseSoloJester,
                TurnPhase::AwaitingPlay if hand == 0 => GameAction::Yield,
                TurnPhase::AwaitingPlay => GameAction::PlayCards { indices: vec![0] },
            };
            let _ = apply_action(&mut room, &action, Some(me));
            record_history(db, id, crate::action_type(&action), &action, &room.game).await;
        }
        assert_ne!(room.game.status, GameStatus::InProgress);
        room.game
    }

    const DAY: &str = "2026-12-07";

    #[tokio::test]
    async fn a_deal_drawn_before_a_rules_change_keeps_its_old_rules() {
        let db = db().await;
        // A seed whose version 4 solo hand has no Diamond, so the old deal and
        // today's deal of it differ: dealing it the new way would show.
        let seed = crate::test_support::solo_seed_without_v4_diamond();
        // Drawn before the column existed, so it reads as version 4.
        sqlx::query("INSERT INTO daily_seeds (day, player_count, seed) VALUES (?1, 1, ?2)")
            .bind(DAY)
            .bind(seed as i64)
            .execute(&db)
            .await
            .unwrap();
        let old = seed_for(&db, DAY, 1).await.unwrap();
        assert_eq!(old, DailyDeal { seed, player_count: 1, rules_version: 4 });
        let dealt = old.deal();
        assert_eq!(dealt.version, 4);
        assert!(!crate::test_support::opens_with_diamond(&dealt), "dealt under version 4, not today's rules");
        assert_ne!(dealt.players[0].hand, GameState::new_with_seed(seed, 1).players[0].hand);
        // A deal first drawn now is dealt under today's rules.
        assert_eq!(seed_for(&db, DAY, 2).await.unwrap().rules_version, RULES_VERSION);
    }

    #[tokio::test]
    async fn a_rules_version_this_build_cannot_deal_is_an_error_not_a_panic() {
        let db = db().await;
        for (size, version) in [(1, i64::from(RULES_VERSION) + 1), (2, i64::from(OLDEST_DEALABLE_VERSION) - 1), (3, -1)] {
            sqlx::query("INSERT INTO daily_seeds (day, player_count, seed, rules_version) VALUES (?1, ?2, 7, ?3)")
                .bind(DAY)
                .bind(size)
                .bind(version)
                .execute(&db)
                .await
                .unwrap();
            let error = seed_for(&db, DAY, size).await.expect_err("an undealable version is refused");
            assert!(error.to_string().contains(&format!("rules version {version}")), "{error}");
        }
    }

    #[tokio::test]
    async fn a_days_deal_is_drawn_once_per_size() {
        let db = db().await;
        let solo = seed_for(&db, DAY, 1).await.unwrap().seed;
        assert_eq!(seed_for(&db, DAY, 1).await.unwrap().seed, solo, "the same all day");
        assert_ne!(seed_for(&db, DAY, 2).await.unwrap().seed, solo, "each size its own");
        assert_ne!(seed_for(&db, "2026-12-08", 1).await.unwrap().seed, solo, "each day its own");
    }

    #[tokio::test]
    async fn only_the_first_finish_of_the_days_deal_is_scored() {
        let db = db().await;
        let deal = seed_for(&db, DAY, 1).await.unwrap();
        let game = play(&db, "R1", deal).await;
        assert!(record(&db, DAY, "R1", &game, &[Some(1)]).await.unwrap(), "Ann's first finish");
        let again = play(&db, "R2", deal).await;
        assert!(!record(&db, DAY, "R2", &again, &[Some(1)]).await.unwrap(), "Ann again: not scored");
        assert!(record(&db, DAY, "R2", &again, &[Some(2)]).await.unwrap(), "Bob's first");
        assert!(!record(&db, DAY, "R3", &again, &[None]).await.unwrap(), "nobody to credit");

        let other = play(&db, "R4", DailyDeal { seed: deal.seed ^ 1, ..deal }).await;
        assert!(!record(&db, DAY, "R4", &other, &[Some(3)]).await.unwrap(), "not the day's deal");

        let board = boards(&db, DAY).await.unwrap();
        assert_eq!(board[0].entries.len(), 2);
        assert_eq!(board[0].entries[0].turns, board[0].entries[1].turns, "same deal, same moves");
        assert_eq!(board[0].entries[0].names, ["Ann"], "a tie goes to who finished first");
        assert!(board[0].entries[0].turns > 0);
        assert!(board[1..].iter().all(|b| b.entries.is_empty()));

        let ann = mine(&db, 1, DAY).await.unwrap();
        assert_eq!(ann.played.len(), 1);
        assert_eq!(ann.streak, 1);
        assert_eq!(mine(&db, 3, DAY).await.unwrap(), Mine { played: Vec::new(), streak: 0 });
    }

    #[tokio::test]
    async fn a_table_is_scored_only_if_nobody_at_it_has_finished_yet() {
        let db = db().await;
        let deal = seed_for(&db, DAY, 2).await.unwrap();
        let game = play(&db, "T1", deal).await;
        assert!(record(&db, DAY, "T1", &game, &[Some(1), Some(2)]).await.unwrap());
        let again = play(&db, "T2", deal).await;
        assert!(!record(&db, DAY, "T2", &again, &[Some(3), Some(2)]).await.unwrap(), "Bob already finished");
        assert!(!record(&db, DAY, "T2", &again, &[Some(3), Some(3)]).await.unwrap(), "one person, two hands");
        let board = boards(&db, DAY).await.unwrap();
        assert_eq!(board[1].entries.len(), 1);
        assert_eq!(board[1].entries[0].names.len(), 2);
    }

    #[test]
    fn today_is_an_iso_date() {
        let day = today();
        assert_eq!(day.len(), 10);
        assert!(parse_day(&day).is_some());
        assert_eq!(parse_day("2026-02-30"), None);
        assert_eq!(parse_day("nope"), None);
    }
}
