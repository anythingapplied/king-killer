//! Helpers shared by the server's tests (compiled only for tests).
//!
//! # Changes
//!
//! * 2026-12-14: Created, for tests of deals made under older rules (review
//!   of #38).

use king_killer_core::{GameState, Suit};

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
