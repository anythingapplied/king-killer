//! One-off admin command: remove a room, such as a test room, from the
//! database.
//!
//! ```text
//! king-killer-api delete-room <ID>           # dry run: prints what it would remove
//! king-killer-api delete-room <ID> --apply   # removes it
//! ```
//!
//! Removes the room (`games`, with its chat, members and push subscriptions),
//! its action history (`game_history`) and game reviews (`game_reviews`), and
//! the player profiles only this room
//! knew about: linked from no other room, with no recorded result and no other
//! device. A finished game's result stays on the leaderboard - results outlive
//! rooms. Safe to run twice: a second run finds nothing.
//!
//! A running server still holds the room in memory, so restart the machine
//! afterwards (`fly machine restart`), or it is served until the next idle
//! shutdown and saved again if someone acts in it.
//!
//! # Changes
//!
//! * 2026-12-05: Created, to clear the room the 2026-12-04 deploy check left.
//! * 2026-12-23: Also removes the room's game reviews.

use std::collections::{HashMap, HashSet};
use std::fmt;

use sqlx::SqlitePool;

use crate::Room;

/// What a run removed (or, dry, would remove).
#[derive(Debug, Default, PartialEq)]
pub struct Removal {
    pub applied: bool,
    pub found: bool,
    pub history_rows: i64,
    pub profiles: Vec<i64>,
}

impl fmt::Display for Removal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if !self.found {
            return writeln!(f, "no such room; nothing to do");
        }
        let verb = if self.applied { "removed" } else { "would remove (dry run; add --apply)" };
        writeln!(f, "{verb}: the room, {} history row(s), {} profile(s) only it used", self.history_rows, self.profiles.len())
    }
}

/// Removes room `id` (see the module notes). Writes only when `apply`.
pub async fn delete_room(db: &SqlitePool, rooms: &HashMap<String, Room>, id: &str, apply: bool) -> Result<Removal, sqlx::Error> {
    let mut removal = Removal { applied: apply, ..Removal::default() };
    let (found,): (bool,) = sqlx::query_as("SELECT EXISTS (SELECT 1 FROM games WHERE id = ?1)").bind(id).fetch_one(db).await?;
    if !found {
        return Ok(removal);
    }
    removal.found = true;
    (removal.history_rows,) = sqlx::query_as("SELECT COUNT(*) FROM game_history WHERE game_id = ?1").bind(id).fetch_one(db).await?;

    // Profiles this room links to that no other room does.
    let elsewhere: HashSet<i64> =
        rooms.iter().filter(|(other, _)| other.as_str() != id).flat_map(|(_, room)| room.profiles.values().copied()).collect();
    let mut candidates: Vec<i64> = rooms.get(id).map(|room| room.profiles.values().copied().collect()).unwrap_or_default();
    candidates.sort_unstable();
    candidates.dedup();
    for player in candidates.into_iter().filter(|p| !elsewhere.contains(p)) {
        let (in_use,): (bool,) = sqlx::query_as(
            "SELECT EXISTS (SELECT 1 FROM game_result_players WHERE player_id = ?1) \
             OR EXISTS (SELECT 1 FROM player_devices WHERE player_id = ?1)",
        )
        .bind(player)
        .fetch_one(db)
        .await?;
        if !in_use {
            removal.profiles.push(player);
        }
    }

    if apply {
        let mut tx = db.begin().await?;
        sqlx::query("DELETE FROM game_history WHERE game_id = ?1").bind(id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM game_reviews WHERE game_id = ?1").bind(id).execute(&mut *tx).await?;
        sqlx::query("DELETE FROM games WHERE id = ?1").bind(id).execute(&mut *tx).await?;
        for player in &removal.profiles {
            sqlx::query("DELETE FROM link_codes WHERE player_id = ?1").bind(player).execute(&mut *tx).await?;
            sqlx::query("DELETE FROM players WHERE id = ?1").bind(player).execute(&mut *tx).await?;
        }
        tx.commit().await?;
    }
    Ok(removal)
}

#[cfg(test)]
mod tests {
    use super::*;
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

    async fn count(db: &SqlitePool, sql: &'static str) -> i64 {
        sqlx::query_as::<_, (i64,)>(sql).fetch_one(db).await.unwrap().0
    }

    fn room(id: &str, profiles: &[(&str, i64)]) -> Room {
        Room {
            id: id.into(),
            members: Vec::new(),
            game: GameState::new(2),
            chat: Vec::new(),
            live: HashMap::new(),
            last_starter: None,
            started: Vec::new(),
            push_subs: HashMap::new(),
            undo: Vec::new(),
            profiles: profiles.iter().map(|(t, p)| (t.to_string(), *p)).collect(),
            daily: None,
        }
    }

    async fn setup() -> (SqlitePool, HashMap<String, Room>) {
        let db = db().await;
        exec(&db, "INSERT INTO games (id, state_json) VALUES ('TEST01', '{}'), ('KEEP01', '{}')").await;
        exec(&db, "INSERT INTO game_history (game_id, action_type, action_json, seed, version) VALUES ('TEST01', 'new_game', '{}', 1, 4), ('KEEP01', 'new_game', '{}', 1, 4)").await;
        exec(&db, "INSERT INTO game_reviews (game_id, seed, method, review_json) VALUES ('TEST01', 1, 1, '{}'), ('KEEP01', 1, 1, '{}')").await;
        // 1, 2: only the test room. 3: also in KEEP01. 4: has a result.
        exec(&db, "INSERT INTO players (id, secret_hash, name) VALUES (1, 'a', 'A'), (2, 'b', 'B'), (3, 'c', 'C'), (4, 'd', 'D')").await;
        exec(&db, "INSERT INTO game_results (id, game_id, seed, player_count, won) VALUES (9, 'OLD', 1, 1, 1)").await;
        exec(&db, "INSERT INTO game_result_players (result_id, player_id, seat) VALUES (9, 4, 0)").await;
        let rooms = [room("TEST01", &[("t1", 1), ("t2", 2), ("t3", 3), ("t4", 4)]), room("KEEP01", &[("k3", 3)])]
            .into_iter()
            .map(|r| (r.id.clone(), r))
            .collect();
        (db, rooms)
    }

    #[tokio::test]
    async fn a_dry_run_reports_and_changes_nothing() {
        let (db, rooms) = setup().await;
        let removal = delete_room(&db, &rooms, "TEST01", false).await.unwrap();
        assert_eq!(removal, Removal { applied: false, found: true, history_rows: 1, profiles: vec![1, 2] });
        assert_eq!(count(&db, "SELECT COUNT(*) FROM games").await, 2);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM players").await, 4);
    }

    #[tokio::test]
    async fn apply_removes_the_room_its_history_and_only_its_own_profiles() {
        let (db, rooms) = setup().await;
        delete_room(&db, &rooms, "TEST01", true).await.unwrap();
        assert_eq!(count(&db, "SELECT COUNT(*) FROM games WHERE id = 'TEST01'").await, 0);
        assert_eq!(count(&db, "SELECT COUNT(*) FROM game_history").await, 1, "the other room's history stays");
        assert_eq!(count(&db, "SELECT COUNT(*) FROM game_reviews").await, 1, "so does its review");
        assert_eq!(count(&db, "SELECT COUNT(*) FROM players").await, 2, "3 (another room) and 4 (a result) stay");
        let again = delete_room(&db, &rooms, "TEST01", true).await.unwrap();
        assert!(!again.found, "a second run finds nothing");
    }
}
