//! Helpers shared by the server's tests (compiled only for tests).
//!
//! # Changes
//!
//! * 2026-12-14: Created, for tests of deals made under older rules (review
//!   of #38).
//! * 2026-12-23: `careless_game_under` moved here from replay.rs, for the
//!   review tests; `test_db`.

use king_killer_core::{GameState, GameStatus, RULES_VERSION, Suit, TurnPhase};
use sqlx::sqlite::{SqlitePool, SqlitePoolOptions};

use crate::replay::{DEAL_ROW, scratch_room};
use crate::{GameAction, action_type, apply_action};

/// Whether the first seat's hand holds a Diamond.
pub fn opens_with_diamond(game: &GameState) -> bool {
    game.players[0].hand.iter().any(|card| card.suit == Some(Suit::Diamonds))
}

/// The first seed whose solo deal under rules version 4 opens with no
/// Diamond, so that deal and today's deal of the same seed differ. About one
/// seed in thirteen qualifies, so the search ends within a few dozen.
pub fn solo_seed_without_v4_diamond() -> u64 {
    (0..10_000u64)
        .find(|&seed| !opens_with_diamond(&GameState::new_with_seed_under(seed, 1, 4)))
        .expect("some solo deal under version 4 opens without a Diamond")
}

/// An empty in-memory database with every migration applied.
pub async fn test_db() -> SqlitePool {
    let pool = SqlitePoolOptions::new().max_connections(1).connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("./migrations").run(&pool).await.unwrap();
    pool
}

/// The history rows of a careless game under today's rules.
pub fn careless_game(players: u32, seed: u64) -> Vec<(String, String, i64)> {
    careless_game_under(players, seed, RULES_VERSION).0
}

/// Plays a whole game through `apply_action`, recording rows the way the
/// server does - refused moves included - with a simple, varied player:
/// it plays its first card, sometimes yields, takes moves back, and
/// discards everything when hit. Returns the rows and the final table.
pub fn careless_game_under(players: u32, seed: u64, rules_version: u32) -> (Vec<(String, String, i64)>, GameState) {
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
