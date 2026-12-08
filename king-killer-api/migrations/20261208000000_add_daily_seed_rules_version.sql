-- 20261208000000_add_daily_seed_rules_version.sql
-- The rules version each daily deal is dealt under. A day's deal must stay
-- the same all day, so a rules change that alters deals (version 5: a solo
-- hand always opens with a Diamond) only reaches deals first drawn after it
-- ships. Deals drawn before this column existed were dealt under version 4.
--
-- Changes:
-- - 2026-12-08: Created.

ALTER TABLE daily_seeds ADD COLUMN rules_version INTEGER NOT NULL DEFAULT 4;
