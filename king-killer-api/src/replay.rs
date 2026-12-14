//! Replays: a finished game rebuilt move by move from `game_history`.
//!
//! Each deal records its starting state as a `deal` row (`record_deal` in
//! main.rs, written when a room is created and on every `NewGame`/`Reset`).
//! A replay starts from that state and runs every later row with the same
//! seed through the server's own `apply_action`, undo stack included, so it
//! plays out exactly as the table did. Rows are recorded even when the engine
//! refused the move; a refused move changes nothing, so the replay refuses it
//! too and skips it.
//!
//! A replay is only served once the deal is over (Won or Lost): before then
//! it would show everyone's hand and the deck order. Deals from before `deal`
//! rows existed (2026-12-07), or recorded under an older `RULES_VERSION`,
//! can't be rebuilt and say so.
//!
//! # Changes
//!
//! * 2026-12-07: Created.
//! * 2026-12-07: `turns`, for ranking the daily challenge.
//! * 2026-12-08: Accepts any version from `PLAY_RULES_SINCE` up, since
//!   version 5 changed only the deal and a replay starts from the stored one.
//! * 2026-12-14: The version 4 replay test uses a real version 4 solo deal
//!   (review of #38).

use std::collections::HashMap;

use king_killer_core::{GameState, GameStatus, LogEntry, PLAY_RULES_SINCE, RULES_VERSION};
use serde::Serialize;
use sqlx::SqlitePool;

use crate::{apply_action, GameAction, Room};

/// The `game_history.action_type` of a deal's starting state.
pub const DEAL_ROW: &str = "deal";

/// One step of a replay: the table after a move.
#[derive(Debug, Clone, Serialize)]
pub struct Frame {
    /// The move's `game_history.action_type` ("play_cards", "undo"...), or
    /// "deal" for the opening frame.
    pub action: String,
    /// The table after it, with every hand and pile visible. `game_log` holds
    /// only what this move added (a replay steps through the log anyway).
    pub game: GameState,
}

/// Why a replay can't be shown, or the replay itself.
#[derive(Debug)]
pub enum Replay {
    /// No starting state recorded for that deal.
    NotRecorded,
    /// Recorded under other rules; it would replay into a different game.
    OldRules,
    /// Still being played.
    NotFinished,
    Ready(Vec<Frame>),
}

/// Rebuilds `game_id`'s deal `seed` from its history.
pub async fn load(db: &SqlitePool, game_id: &str, seed: u64) -> Result<Replay, sqlx::Error> {
    let rows: Vec<(String, String, i64)> = sqlx::query_as(
        "SELECT action_type, action_json, version FROM game_history WHERE game_id = ?1 AND seed = ?2 \
         AND id >= COALESCE((SELECT MAX(id) FROM game_history WHERE game_id = ?1 AND seed = ?2 AND action_type = ?3), \
                            (SELECT MAX(id) + 1 FROM game_history)) \
         ORDER BY id",
    )
    .bind(game_id)
    .bind(seed as i64)
    .bind(DEAL_ROW)
    .fetch_all(db)
    .await?;
    Ok(build(rows))
}

/// The pure part of [`load`]: `rows` start with the deal row, oldest first.
pub fn build(rows: Vec<(String, String, i64)>) -> Replay {
    let Some((first_type, first_json, version)) = rows.first() else { return Replay::NotRecorded };
    if first_type != DEAL_ROW {
        return Replay::NotRecorded;
    }
    // A replay starts from the stored deal, so only the rules of play must
    // match: any version whose play is today's will do.
    let playable = i64::from(PLAY_RULES_SINCE)..=i64::from(RULES_VERSION);
    if !playable.contains(version) || rows.iter().any(|row| row.2 != *version) {
        return Replay::OldRules;
    }
    let Ok(start) = serde_json::from_str::<GameState>(first_json) else { return Replay::NotRecorded };

    let mut room = scratch_room(start);
    let mut frames = vec![frame(DEAL_ROW, &room.game, 0)];
    for (action_type, action_json, _) in rows.into_iter().skip(1) {
        let Ok(action) = serde_json::from_str::<GameAction>(&action_json) else { continue };
        let seat = match action {
            // Turn moves were only accepted from the player whose turn it was,
            // and an undo only from the player who made the move it takes back.
            GameAction::PlayCards { .. }
            | GameAction::Yield
            | GameAction::DiscardCards { .. }
            | GameAction::ChooseNextPlayer { .. }
            | GameAction::UseSoloJester => Some(room.game.current_player_index),
            GameAction::Undo => room.undo.last().map(|point| point.seat),
            // A rename changes names on the table; nothing else here affects
            // the game, and a new deal has a new seed so never appears.
            GameAction::SetName { seat, .. } => Some(seat),
            GameAction::SendChat { .. } | GameAction::Ping | GameAction::NewGame { .. } | GameAction::Reset => continue,
        };
        let log_before = room.game.game_log.len();
        let last_before = room.game.game_log.last().cloned();
        if apply_action(&mut room, &action, seat).is_err() {
            continue; // refused at the table too, so nothing changed
        }
        if matches!(action, GameAction::SetName { .. }) {
            continue; // not a move; later frames carry the new name
        }
        let added = new_entries(&room.game.game_log, log_before, last_before.as_ref());
        frames.push(frame(&action_type, &room.game, added));
    }

    if frames.last().is_some_and(|f| f.game.status == GameStatus::InProgress) {
        return Replay::NotFinished;
    }
    Replay::Ready(frames)
}

/// Turns taken in a replay: plays and yields that stood. An undo takes back
/// the latest move still standing (moves that reveal nothing are the only
/// ones that can be undone, and any other move clears what could be), so a
/// stack of moves, popped on each undo, leaves exactly the moves that stood.
pub fn turns(frames: &[Frame]) -> u32 {
    let mut stood: Vec<&str> = Vec::new();
    for frame in frames.iter().skip(1) {
        if frame.action == "undo" {
            stood.pop();
        } else {
            stood.push(&frame.action);
        }
    }
    stood.iter().filter(|a| matches!(**a, "play_cards" | "yield")).count() as u32
}

/// How many entries at the end of `log` a move added. An undo restores an
/// older log and appends one entry; the cap can drop entries from the front.
fn new_entries(log: &[LogEntry], before_len: usize, before_last: Option<&LogEntry>) -> usize {
    let still_there = before_last.is_none_or(|last| log.get(before_len.saturating_sub(1)) == Some(last));
    if log.len() > before_len && still_there { log.len() - before_len } else { log.len().min(1) }
}

fn frame(action: &str, game: &GameState, added: usize) -> Frame {
    let mut game = game.clone();
    let keep = game.game_log.len().saturating_sub(added);
    game.game_log.drain(..keep);
    Frame { action: action.to_string(), game }
}

/// A room holding just this game: `apply_action` needs one for the undo
/// stack and renames.
fn scratch_room(game: GameState) -> Room {
    Room {
        id: String::new(),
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::action_type;
    use king_killer_core::TurnPhase;

    /// Plays a whole game through `apply_action`, recording rows the way the
    /// server does - refused moves included - with a simple, varied player:
    /// it plays its first card, sometimes yields, takes moves back, and
    /// discards everything when hit. Returns the rows and the final table.
    fn play_out(players: u32, seed: u64) -> (Vec<(String, String, i64)>, GameState) {
        play_out_under(players, seed, RULES_VERSION)
    }

    /// [`play_out`] for a deal made under `rules_version`.
    fn play_out_under(players: u32, seed: u64, rules_version: u32) -> (Vec<(String, String, i64)>, GameState) {
        let start = GameState::new_with_seed_under(seed, players, rules_version);
        let version = i64::from(start.version);
        let mut rows = vec![(DEAL_ROW.to_string(), serde_json::to_string(&start).unwrap(), version)];
        let mut room = scratch_room(start);
        let mut step = 0u32;
        while room.game.status == GameStatus::InProgress && step < 2000 {
            step += 1;
            let me = room.game.current_player_index;
            let hand = room.game.players[me].hand.len();
            let action = match room.game.phase {
                _ if step.is_multiple_of(23) => GameAction::DiscardCards { indices: vec![99] }, // refused
                _ if step.is_multiple_of(11) && !room.undo.is_empty() => GameAction::Undo,
                TurnPhase::AwaitingNextPlayer => GameAction::ChooseNextPlayer { index: (me + 1) % players as usize },
                TurnPhase::AwaitingDiscard { .. } => GameAction::DiscardCards { indices: (0..hand).collect() },
                TurnPhase::AwaitingPlay if players > 1 && step.is_multiple_of(7) => GameAction::Yield,
                TurnPhase::AwaitingPlay if hand == 0 && room.game.solo_jesters > 0 => GameAction::UseSoloJester,
                TurnPhase::AwaitingPlay => GameAction::PlayCards { indices: vec![0] },
            };
            let seat = match action {
                GameAction::Undo => room.undo.last().map(|p| p.seat),
                _ => Some(me),
            };
            let _ = apply_action(&mut room, &action, seat);
            rows.push((action_type(&action).to_string(), serde_json::to_string(&action).unwrap(), version));
            if step == 5 {
                let rename = GameAction::SetName { seat: 0, name: "Renamed".into() };
                let _ = apply_action(&mut room, &rename, Some(0));
                rows.push((action_type(&rename).to_string(), serde_json::to_string(&rename).unwrap(), version));
                let chat = GameAction::SendChat { text: "gl".into() };
                rows.push((action_type(&chat).to_string(), serde_json::to_string(&chat).unwrap(), version));
            }
        }
        assert_ne!(room.game.status, GameStatus::InProgress, "the test player should finish a game");
        (rows, room.game)
    }

    fn without_log(game: &GameState) -> serde_json::Value {
        let mut game = game.clone();
        game.game_log.clear();
        serde_json::to_value(game).unwrap()
    }

    #[test]
    fn a_replay_ends_exactly_where_the_table_did() {
        for players in 1..=4 {
            for seed in [1, 42, 9_001] {
                let (rows, end) = play_out(players, seed);
                let Replay::Ready(frames) = build(rows) else { panic!("{players}p seed {seed}: no replay") };
                let last = frames.last().unwrap();
                assert_eq!(without_log(&last.game), without_log(&end), "{players}p seed {seed}");
                assert_eq!(frames[0].action, DEAL_ROW);
                assert!(frames.iter().all(|f| f.action != "send_chat" && f.action != "set_name"), "only moves are frames");
                assert_eq!(last.game.players[0].name, "Renamed", "a rename carries into later frames");
            }
        }
    }

    fn frame_of(action: &str) -> Frame {
        Frame { action: action.into(), game: GameState::new_with_seed(1, 1) }
    }

    #[test]
    fn turns_count_plays_and_yields_that_stood() {
        let frames: Vec<Frame> = ["deal", "play_cards", "discard_cards", "play_cards", "undo", "yield", "use_solo_jester", "play_cards"]
            .iter()
            .map(|a| frame_of(a))
            .collect();
        assert_eq!(turns(&frames), 3, "the undone play doesn't count; discards and Jesters aren't turns");
        assert_eq!(turns(&frames[..1]), 0);
    }

    #[test]
    fn frames_carry_only_what_each_move_logged() {
        let (rows, _) = play_out(1, 7);
        let Replay::Ready(frames) = build(rows) else { panic!("no replay") };
        assert!(frames[0].game.game_log.len() <= 1, "the deal logs at most its first enemy");
        assert!(frames.iter().skip(1).all(|f| !f.game.game_log.is_empty()), "every move logged something");
        // Undos are rare (a move that reveals a card clears the stack), so look
        // across several games for some.
        let mut undos = 0;
        for seed in 1..40 {
            let (rows, _) = play_out(2 + (seed % 3) as u32, seed);
            let Replay::Ready(frames) = build(rows) else { panic!("no replay") };
            for f in frames.iter().filter(|f| f.action == "undo") {
                assert_eq!(f.game.game_log.len(), 1, "an undo shows just its own entry");
                undos += 1;
            }
        }
        assert!(undos > 0, "the test player should have taken some moves back");
    }

    #[test]
    fn unfinished_old_or_missing_deals_are_refused() {
        let (mut rows, _) = play_out(1, 3);
        assert!(matches!(build(rows[..rows.len() - 1].to_vec()), Replay::NotFinished));
        rows[2].2 = 3;
        assert!(matches!(build(rows.clone()), Replay::OldRules));
        assert!(matches!(build(rows[1..].to_vec()), Replay::NotRecorded), "no deal row");
        assert!(matches!(build(Vec::new()), Replay::NotRecorded));
    }

    #[test]
    fn games_from_older_rules_with_todays_play_still_replay() {
        // Version 5 changed only the deal, so a game recorded under 4 replays.
        // A solo seed with no Diamond under version 4 makes the stored deal
        // differ from today's deal of the same seed, so the replay must start
        // from the stored deal to end where the table did.
        let seed = crate::test_support::solo_seed_without_v4_diamond();
        let (mut rows, end) = play_out_under(1, seed, 4);
        assert_eq!(end.version, 4);
        assert!(rows.iter().all(|row| row.2 == 4), "every row recorded under version 4");
        let Replay::Ready(frames) = build(rows.clone()) else { panic!("a version 4 game should replay") };
        assert_eq!(frames[0].game.players[0].hand, GameState::new_with_seed_under(seed, 1, 4).players[0].hand);
        assert_ne!(frames[0].game.players[0].hand, GameState::new_with_seed(seed, 1).players[0].hand);
        assert_eq!(without_log(&frames.last().unwrap().game), without_log(&end));
        // Versions before PLAY_RULES_SINCE are still refused.
        rows.iter_mut().for_each(|row| row.2 = i64::from(PLAY_RULES_SINCE) - 1);
        assert!(matches!(build(rows), Replay::OldRules));
    }

    #[tokio::test]
    async fn load_reads_only_the_latest_deal_of_that_seed() {
        let db = sqlx::sqlite::SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("./migrations").run(&db).await.unwrap();
        let (rows, end) = play_out(2, 5);
        sqlx::query("INSERT INTO games (id, state_json) VALUES ('R1', '{}')").execute(&db).await.unwrap();
        // Noise first: another seed's row, and an older row of this seed before its deal.
        for (kind, json, seed) in [("yield", "\"Yield\"", 6i64), ("yield", "\"Yield\"", 5)] {
            sqlx::query("INSERT INTO game_history (game_id, action_type, action_json, seed, version) VALUES ('R1', ?1, ?2, ?3, ?4)")
                .bind(kind).bind(json).bind(seed).bind(i64::from(RULES_VERSION)).execute(&db).await.unwrap();
        }
        for (kind, json, version) in &rows {
            sqlx::query("INSERT INTO game_history (game_id, action_type, action_json, seed, version) VALUES ('R1', ?1, ?2, 5, ?3)")
                .bind(kind).bind(json).bind(version).execute(&db).await.unwrap();
        }
        let Replay::Ready(frames) = load(&db, "R1", 5).await.unwrap() else { panic!("no replay") };
        assert_eq!(without_log(&frames.last().unwrap().game), without_log(&end));
        assert!(matches!(load(&db, "R1", 6).await.unwrap(), Replay::NotRecorded));
        assert!(matches!(load(&db, "NOPE", 5).await.unwrap(), Replay::NotRecorded));
    }
}
