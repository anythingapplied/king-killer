-- Linking another device to a player profile with a one-time code (see
-- king-killer-api/src/profiles.rs). No passwords: each linked browser gets its
-- own random cookie secret, stored here only as a SHA-256, like the first one
-- in players.secret_hash. Times are UTC. Rerunnable: IF NOT EXISTS throughout.

-- Every browser after the first that holds a profile.
CREATE TABLE IF NOT EXISTS player_devices (
    secret_hash TEXT PRIMARY KEY,
    player_id INTEGER NOT NULL REFERENCES players (id) ON DELETE CASCADE,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
);

CREATE INDEX IF NOT EXISTS player_devices_player_id ON player_devices (player_id);

-- Outstanding link codes: single use, short-lived, one per player at a time.
CREATE TABLE IF NOT EXISTS link_codes (
    code_hash TEXT PRIMARY KEY,
    player_id INTEGER NOT NULL REFERENCES players (id) ON DELETE CASCADE,
    expires_at DATETIME NOT NULL
);

CREATE INDEX IF NOT EXISTS link_codes_player_id ON link_codes (player_id);
