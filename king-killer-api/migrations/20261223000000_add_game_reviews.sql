-- 20261223000000_add_game_reviews.sql
-- The review of each finished game: its best and worst move. Working one out
-- takes seconds, so it is done once and kept. Holds seats and cards, never
-- names. See king-killer-api/src/review.rs. Times are UTC.
-- Rerunnable: the statement is IF NOT EXISTS.
--
-- Changes:
-- - 2026-12-23: Created.

CREATE TABLE IF NOT EXISTS game_reviews (
    game_id TEXT NOT NULL REFERENCES games (id) ON DELETE CASCADE,
    seed INTEGER NOT NULL,
    -- king_killer_core::review::REVIEW_METHOD when it was made; a review made
    -- another way is made again.
    method INTEGER NOT NULL,
    review_json TEXT NOT NULL,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (game_id, seed)
);
