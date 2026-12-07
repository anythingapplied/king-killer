/**
 * stats.ts - reads this browser's own record from `GET /api/profile/stats`
 * and the helpers the My stats screen shows it with.
 *
 * The server answers only for the profile in this browser's cookie, and
 * `null` when there is no profile yet (king-killer-api/src/profiles.rs,
 * `player_stats`).
 *
 * Changes:
 * - 2026-12-07: Recent games carry their room and seed, for replays.
 * - 2026-12-05: Created, for personal stats.
 */
import { apiFetch } from './api';

export interface SizeRecord {
    player_count: number;
    games: number;
    wins: number;
}

export interface RecentGame {
    /** The room and deal, for the replay. The seed is text (64-bit). */
    game_id: string;
    seed: string;
    /** UTC, "YYYY-MM-DD HH:MM:SS". */
    finished_at: string;
    player_count: number;
    won: boolean;
    teammates: string[];
}

export interface PlayerStats {
    name: string;
    by_size: SizeRecord[];
    current_streak: number;
    best_streak: number;
    recent: RecentGame[];
}

/** Loads the record; `null` for a browser with no profile yet. */
export const fetchMyStats = async (signal?: AbortSignal): Promise<PlayerStats | null> => {
    const res = await apiFetch('/api/profile/stats', { signal });
    if (!res.ok) throw new Error(`Your stats answered ${res.status}`);
    const body: unknown = await res.json();
    if (body === null) return null;
    if (!isStats(body)) throw new Error('Your stats answered in an unexpected shape');
    return body;
};

// Checked before use (Standards 1.2), like the leaderboard.
const isSize = (v: unknown): v is SizeRecord => {
    const r = v as SizeRecord;
    return !!r && typeof r.player_count === 'number' && typeof r.games === 'number' && typeof r.wins === 'number';
};

const isRecent = (v: unknown): v is RecentGame => {
    const g = v as RecentGame;
    return !!g && typeof g.game_id === 'string' && typeof g.seed === 'string' && typeof g.finished_at === 'string' && typeof g.player_count === 'number'
        && typeof g.won === 'boolean' && Array.isArray(g.teammates) && g.teammates.every(t => typeof t === 'string');
};

export const isStats = (v: unknown): v is PlayerStats => {
    const s = v as PlayerStats;
    return !!s && typeof s.name === 'string' && Array.isArray(s.by_size) && s.by_size.every(isSize)
        && typeof s.current_streak === 'number' && typeof s.best_streak === 'number'
        && Array.isArray(s.recent) && s.recent.every(isRecent);
};

/** Whole-number win rate, "67%"; "-" with no games. */
export const winPercent = (r: { games: number; wins: number }): string =>
    r.games > 0 ? `${Math.round((r.wins / r.games) * 100)}%` : '-';

/** Totals across every table size. */
export const totals = (sizes: SizeRecord[]): { games: number; wins: number } =>
    sizes.reduce((sum, r) => ({ games: sum.games + r.games, wins: sum.wins + r.wins }), { games: 0, wins: 0 });

/** A server UTC time shown as a short local date, e.g. "Dec 3". Unparseable -> as given. */
export const shortDate = (utc: string, locale?: string): string => {
    const at = new Date(utc.replace(' ', 'T') + 'Z');
    return Number.isNaN(at.getTime()) ? utc : at.toLocaleDateString(locale, { month: 'short', day: 'numeric' });
};

export const sizeLabel = (n: number): string => (n === 1 ? 'Solo' : `${n} players`);
