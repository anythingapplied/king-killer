//! One-off backfill: puts games that finished before the leaderboard existed
//! (2026-11-27) onto it.
//!
//! Run on the server, against the live database:
//!
//! ```text
//! king-killer-api backfill-results           # dry run: prints what it would do
//! king-killer-api backfill-results --apply   # writes it
//! king-killer-api backfill-results --alias "LAA=LA"   # LAA is the same person as LA
//! ```
//!
//! `--alias OLD=NEW` (repeatable, any case) credits a seat named OLD as if it
//! were named NEW, for someone who played under another name.
//!
//! # What it reads
//!
//! Only the game each room still holds (`games.state_json`), when that game is
//! Won or Lost. Earlier deals in a room are gone; `game_history` could replay
//! some of them, but most ran under older rules, so they are left out.
//!
//! # Who gets the credit, per seat
//!
//! 1. The profile the room already links to that seat's member, if any.
//! 2. Otherwise the seat's name, ignoring case and surrounding spaces: exactly
//!    one real profile with that name gets it.
//! 3. No real profile with that name (after any `--alias`): a placeholder profile for the name,
//!    created once and reused. Its `secret_hash` is `backfill:<name>`, which no
//!    SHA-256 hex can equal, so no browser can ever sign in as it.
//!
//! A game is skipped, and listed, when any seat is unnamed (there's no one to
//! credit) or its name matches more than one real profile (a person must pick).
//!
//! # Safe to run twice
//!
//! A game already in `game_results` (same room and seed) is left alone, and a
//! placeholder is found again by its fixed `secret_hash`. Each result is dated
//! by the room's last activity (`games.updated_at`), the closest record of
//! when it ended, and doesn't count as anyone using their profile.
//!
//! # Changes
//!
//! * 2026-12-04: Created, to bring past games onto the leaderboard.
//! * 2026-12-04: `--alias OLD=NEW`, for a player who used another name.

use std::collections::HashMap;
use std::fmt;

use king_killer_core::GameStatus;
use sqlx::SqlitePool;

use crate::{profiles, Room};

/// Marks a placeholder profile's `secret_hash`. A real one is 64 hex digits.
const PLACEHOLDER_PREFIX: &str = "backfill:";

/// Who a seat is credited to.
#[derive(Debug, Clone, PartialEq)]
enum Credit {
    Profile(i64),
    /// The placeholder for this name (as typed), made on `--apply`.
    Placeholder(String),
}

/// What a run did (or, dry, would do). Names appear here because only the
/// person running it sees this, on the server's console.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub applied: bool,
    pub finished: usize,
    /// (room, player count, won)
    pub recorded: Vec<(String, usize, bool)>,
    pub already_recorded: usize,
    /// Rooms whose game has an unnamed seat.
    pub unnamed: Vec<String>,
    /// (room, name) where the name matches several real profiles.
    pub ambiguous: Vec<(String, String)>,
    /// Names given a placeholder profile, sorted.
    pub placeholders: Vec<String>,
}

impl fmt::Display for Report {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let verb = if self.applied { "recorded" } else { "would record (dry run; add --apply)" };
        writeln!(f, "finished games in rooms: {}", self.finished)?;
        writeln!(f, "already on the leaderboard: {}", self.already_recorded)?;
        writeln!(f, "{verb}: {}", self.recorded.len())?;
        for (room, players, won) in &self.recorded {
            writeln!(f, "  {room}: {players} player(s), {}", if *won { "won" } else { "lost" })?;
        }
        writeln!(f, "placeholder profiles for: {}", self.placeholders.join(", "))?;
        writeln!(f, "skipped, a seat has no name: {}", self.unnamed.join(", "))?;
        writeln!(f, "skipped, name matches several profiles (decide by hand): {}", self.ambiguous.len())?;
        for (room, name) in &self.ambiguous {
            writeln!(f, "  {room}: {name}")?;
        }
        Ok(())
    }
}

fn match_key(name: &str) -> String {
    name.trim().to_lowercase()
}

/// Parses `OLD=NEW` into the alias map `backfill` takes (keys matched any
/// case). `None` when either side is blank.
pub fn parse_alias(text: &str) -> Option<(String, String)> {
    let (old, new) = text.split_once('=')?;
    let (old, new) = (old.trim(), new.trim());
    (!old.is_empty() && !new.is_empty()).then(|| (match_key(old), new.to_string()))
}

/// Credits finished games in `rooms` to profiles. Writes only when `apply`.
/// `aliases` maps a seat's name (from [`parse_alias`]) to the name to credit.
pub async fn backfill(
    db: &SqlitePool,
    rooms: &HashMap<String, Room>,
    apply: bool,
    aliases: &HashMap<String, String>,
) -> Result<Report, sqlx::Error> {
    let mut report = Report { applied: apply, ..Report::default() };

    // Real profiles by name; placeholders are found by their hash instead.
    let mut by_name: HashMap<String, Vec<i64>> = HashMap::new();
    let profiles_rows: Vec<(i64, String, String)> = sqlx::query_as("SELECT id, name, secret_hash FROM players").fetch_all(db).await?;
    for (id, name, hash) in profiles_rows {
        if !hash.starts_with(PLACEHOLDER_PREFIX) && !name.trim().is_empty() {
            by_name.entry(match_key(&name)).or_default().push(id);
        }
    }
    let updated: HashMap<String, String> =
        sqlx::query_as::<_, (String, String)>("SELECT id, updated_at FROM games").fetch_all(db).await?.into_iter().collect();

    // Rooms in id order, so the report and placeholder ids are repeatable.
    let mut ids: Vec<&String> = rooms.keys().collect();
    ids.sort();
    for id in ids {
        let room = &rooms[id];
        let won = match room.game.status {
            GameStatus::Won => true,
            GameStatus::Lost(_) => false,
            GameStatus::InProgress => continue,
        };
        report.finished += 1;

        let (exists,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM game_results WHERE game_id = ?1 AND seed = ?2)")
            .bind(id)
            .bind(room.game.seed as i64)
            .fetch_one(db)
            .await?;
        if exists {
            report.already_recorded += 1;
            continue;
        }

        let Some(credits) = credit_seats(room, &by_name, aliases, &mut report) else { continue };

        let mut seats = Vec::with_capacity(credits.len());
        for credit in &credits {
            seats.push(match credit {
                Credit::Profile(player) => Some(*player),
                Credit::Placeholder(name) => {
                    if !report.placeholders.contains(name) {
                        report.placeholders.push(name.clone());
                    }
                    if apply { Some(placeholder_profile(db, name).await?) } else { None }
                }
            });
        }
        if apply {
            profiles::write_result(db, id, &room.game, &seats, updated.get(id).map(String::as_str)).await?;
        }
        report.recorded.push((id.clone(), seats.len(), won));
    }
    report.placeholders.sort();
    Ok(report)
}

/// Who each seat of a finished game goes to, or `None` (noted in the report)
/// when the game can't be credited.
fn credit_seats(
    room: &Room,
    by_name: &HashMap<String, Vec<i64>>,
    aliases: &HashMap<String, String>,
    report: &mut Report,
) -> Option<Vec<Credit>> {
    let mut credits = Vec::with_capacity(room.game.players.len());
    for (seat, player) in room.game.players.iter().enumerate() {
        let member = room.members.iter().find(|m| m.seat == seat);
        if let Some(linked) = member.filter(|m| !m.token.is_empty()).and_then(|m| room.profiles.get(&m.token)) {
            credits.push(Credit::Profile(*linked));
            continue;
        }
        let name = member.map(|m| m.name.trim()).filter(|n| !n.is_empty()).unwrap_or(player.name.trim());
        if name.is_empty() {
            report.unnamed.push(room.id.clone());
            return None;
        }
        let name = aliases.get(&match_key(name)).map_or(name, String::as_str);
        match by_name.get(&match_key(name)).map(Vec::as_slice) {
            Some([only]) => credits.push(Credit::Profile(*only)),
            Some([_, _, ..]) => {
                report.ambiguous.push((room.id.clone(), name.to_string()));
                return None;
            }
            _ => credits.push(Credit::Placeholder(name.to_string())),
        }
    }
    Some(credits)
}

/// The placeholder profile for `name`, made the first time it is needed.
async fn placeholder_profile(db: &SqlitePool, name: &str) -> Result<i64, sqlx::Error> {
    let hash = format!("{PLACEHOLDER_PREFIX}{}", match_key(name));
    sqlx::query("INSERT OR IGNORE INTO players (secret_hash, name) VALUES (?1, ?2)").bind(&hash).bind(name).execute(db).await?;
    let (id,): (i64,) = sqlx::query_as("SELECT id FROM players WHERE secret_hash = ?1").bind(&hash).fetch_one(db).await?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Member;
    use king_killer_core::GameState;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn db() -> SqlitePool {
        let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&pool).await.unwrap();
        pool
    }

    async fn exec(db: &SqlitePool, sql: &'static str) {
        sqlx::query(sql).execute(db).await.unwrap();
    }

    /// A finished room `id` with these names by seat, saved as last active on 2026-10-01.
    async fn finished_room(db: &SqlitePool, id: &str, names: &[&str], won: bool) -> Room {
        let mut game = GameState::new(names.len() as u32);
        game.status = if won { GameStatus::Won } else { GameStatus::Lost(Default::default()) };
        let members = names
            .iter()
            .enumerate()
            .map(|(seat, name)| Member { seat, name: name.to_string(), host: seat == 0, token: format!("{id}-t{seat}"), joined_seq: seat as u64 })
            .collect();
        for (seat, name) in names.iter().enumerate() {
            game.players[seat].name = name.to_string();
        }
        sqlx::query("INSERT INTO games (id, state_json, updated_at) VALUES (?1, '{}', '2026-10-01 12:00:00')").bind(id).execute(db).await.unwrap();
        Room {
            id: id.into(),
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
        }
    }

    fn rooms(list: Vec<Room>) -> HashMap<String, Room> {
        list.into_iter().map(|r| (r.id.clone(), r)).collect()
    }

    async fn credited(db: &SqlitePool, room: &str) -> Vec<String> {
        sqlx::query_as::<_, (String,)>(
            "SELECT p.name FROM game_result_players gp JOIN game_results r ON r.id = gp.result_id \
             JOIN players p ON p.id = gp.player_id WHERE r.game_id = ?1 ORDER BY gp.seat",
        )
        .bind(room)
        .fetch_all(db)
        .await
        .unwrap()
        .into_iter()
        .map(|(n,)| n)
        .collect()
    }

    #[tokio::test]
    async fn names_match_profiles_or_get_a_placeholder_nobody_can_sign_in_as() {
        let db = db().await;
        exec(&db, "INSERT INTO players (id, secret_hash, name, last_seen_at) VALUES (1, 'h1', 'Ann', '2026-11-30 00:00:00')").await;
        let all = rooms(vec![finished_room(&db, "R1", &[" ann ", "Bob"], true).await]);

        let dry = backfill(&db, &all, false, &HashMap::new()).await.unwrap();
        assert_eq!(dry.recorded.len(), 1);
        assert_eq!(dry.placeholders, ["Bob"]);
        let (results,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM game_results").fetch_one(&db).await.unwrap();
        assert_eq!(results, 0, "a dry run writes nothing");

        let done = backfill(&db, &all, true, &HashMap::new()).await.unwrap();
        assert_eq!(done.recorded, [("R1".to_string(), 2, true)]);
        assert_eq!(credited(&db, "R1").await, ["Ann", "Bob"]);
        let (hash, seen): (String, Option<String>) = sqlx::query_as("SELECT secret_hash, last_seen_at FROM players WHERE name = 'Bob'").fetch_one(&db).await.unwrap();
        assert_eq!(hash, "backfill:bob");
        assert_eq!(seen, None);
        let (finished,): (String,) = sqlx::query_as("SELECT finished_at FROM game_results").fetch_one(&db).await.unwrap();
        assert_eq!(finished, "2026-10-01 12:00:00", "dated by the room's last activity");
        let (ann_seen,): (String,) = sqlx::query_as("SELECT last_seen_at FROM players WHERE id = 1").fetch_one(&db).await.unwrap();
        assert_eq!(ann_seen, "2026-11-30 00:00:00", "an old game isn't a visit");
    }

    #[tokio::test]
    async fn running_it_twice_changes_nothing_and_reuses_placeholders() {
        let db = db().await;
        let all = rooms(vec![finished_room(&db, "R1", &["Cy"], false).await, finished_room(&db, "R2", &["CY"], true).await]);
        backfill(&db, &all, true, &HashMap::new()).await.unwrap();
        let again = backfill(&db, &all, true, &HashMap::new()).await.unwrap();
        assert_eq!(again.already_recorded, 2);
        assert!(again.recorded.is_empty());
        let (players,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM players").fetch_one(&db).await.unwrap();
        assert_eq!(players, 1, "one placeholder for Cy, whatever the case");
    }

    #[tokio::test]
    async fn an_alias_credits_another_name() {
        let db = db().await;
        exec(&db, "INSERT INTO players (id, secret_hash, name) VALUES (1, 'h1', 'La')").await;
        let all = rooms(vec![finished_room(&db, "R1", &["LAA"], true).await]);
        let aliases: HashMap<_, _> = [parse_alias(" laa = LA ").unwrap()].into();
        let report = backfill(&db, &all, true, &aliases).await.unwrap();
        assert!(report.placeholders.is_empty());
        assert_eq!(credited(&db, "R1").await, ["La"]);
        assert_eq!(parse_alias("=LA"), None);
        assert_eq!(parse_alias("LAA"), None);
    }

    #[tokio::test]
    async fn a_linked_profile_wins_over_the_name() {
        let db = db().await;
        exec(&db, "INSERT INTO players (id, secret_hash, name) VALUES (1, 'h1', 'Dee'), (2, 'h2', 'Ed')").await;
        let mut room = finished_room(&db, "R1", &["Ed"], true).await;
        room.profiles.insert("R1-t0".into(), 1);
        backfill(&db, &rooms(vec![room]), true, &HashMap::new()).await.unwrap();
        assert_eq!(credited(&db, "R1").await, ["Dee"]);
    }

    #[tokio::test]
    async fn unnamed_seats_ambiguous_names_and_unfinished_games_are_skipped() {
        let db = db().await;
        exec(&db, "INSERT INTO players (id, secret_hash, name) VALUES (1, 'h1', 'Flo'), (2, 'h2', 'flo')").await;
        let mut running = finished_room(&db, "R3", &["Gus"], true).await;
        running.game.status = GameStatus::InProgress;
        let all = rooms(vec![
            finished_room(&db, "R1", &["Gus", ""], true).await,
            finished_room(&db, "R2", &["Flo"], false).await,
            running,
        ]);
        let report = backfill(&db, &all, true, &HashMap::new()).await.unwrap();
        assert_eq!(report.finished, 2);
        assert_eq!(report.unnamed, ["R1"]);
        assert_eq!(report.ambiguous, [("R2".to_string(), "Flo".to_string())]);
        assert!(report.recorded.is_empty());
        let (players,): (i64,) = sqlx::query_as("SELECT COUNT(*) FROM players").fetch_one(&db).await.unwrap();
        assert_eq!(players, 2, "no placeholder for a skipped game");
    }

    #[tokio::test]
    async fn a_game_the_server_already_recorded_is_left_alone() {
        let db = db().await;
        let room = finished_room(&db, "R1", &["Hal"], true).await;
        profiles::record_result(&db, "R1", &room.game, &[None]).await.unwrap();
        let report = backfill(&db, &rooms(vec![room]), true, &HashMap::new()).await.unwrap();
        assert_eq!(report.already_recorded, 1);
        assert!(report.placeholders.is_empty());
    }
}
