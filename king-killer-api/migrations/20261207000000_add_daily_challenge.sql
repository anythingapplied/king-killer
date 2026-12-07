-- The daily challenge: one deal per table size per UTC day, the same for
-- everyone. See king-killer-api/src/daily.rs. Times are UTC.
-- Rerunnable: every statement is IF NOT EXISTS.

-- Each day's deals. The seed is drawn at random by the server the first time
-- a size is asked for that day, so nobody can work it out in advance.
CREATE TABLE IF NOT EXISTS daily_seeds (
    day TEXT NOT NULL,
    player_count INTEGER NOT NULL,
    seed INTEGER NOT NULL,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    PRIMARY KEY (day, player_count)
);

-- A scored challenge: the first finish of that day's deal for everyone who
-- played it. turns counts plays and yields that stood (undone ones don't).
CREATE TABLE IF NOT EXISTS daily_results (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    day TEXT NOT NULL,
    player_count INTEGER NOT NULL,
    game_id TEXT NOT NULL,
    won INTEGER NOT NULL,
    turns INTEGER NOT NULL,
    finished_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    UNIQUE (game_id, day, player_count)
);

CREATE INDEX IF NOT EXISTS daily_results_day ON daily_results (day, player_count);

-- Who played each scored challenge. The UNIQUE is the first-finish rule: a
-- person is scored once per day and table size.
CREATE TABLE IF NOT EXISTS daily_result_players (
    result_id INTEGER NOT NULL REFERENCES daily_results (id) ON DELETE CASCADE,
    player_id INTEGER NOT NULL REFERENCES players (id),
    day TEXT NOT NULL,
    player_count INTEGER NOT NULL,
    seat INTEGER NOT NULL,
    PRIMARY KEY (result_id, player_id),
    UNIQUE (day, player_count, player_id)
);

CREATE INDEX IF NOT EXISTS daily_result_players_player_id ON daily_result_players (player_id);
