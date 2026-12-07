/**
 * daily.ts - today's challenge from `GET /api/daily`
 * (king-killer-api/src/daily.rs): the boards for each table size, and how
 * this browser's player is doing. The day is UTC.
 *
 * Changes:
 * - 2026-12-07: Created, for the daily challenge.
 */
import { apiFetch } from './api';

export interface DailyEntry {
    names: string[];
    won: boolean;
    turns: number;
}

export interface DailyBoard {
    player_count: number;
    entries: DailyEntry[];
}

export interface DailyPlayed {
    player_count: number;
    won: boolean;
    turns: number;
}

export interface DailyMine {
    played: DailyPlayed[];
    streak: number;
}

export interface Daily {
    /** YYYY-MM-DD, UTC. */
    day: string;
    boards: DailyBoard[];
    /** null for a browser with no profile yet. */
    mine: DailyMine | null;
}

export const fetchDaily = async (signal?: AbortSignal): Promise<Daily> => {
    const res = await apiFetch('/api/daily', { signal });
    if (!res.ok) throw new Error(`Today's challenge answered ${res.status}`);
    const body: unknown = await res.json();
    if (!isDaily(body)) throw new Error("Today's challenge answered in an unexpected shape");
    return body;
};

// Checked before use (Standards 1.2).
const isResult = (v: unknown): v is DailyPlayed => {
    const r = v as DailyPlayed;
    return !!r && typeof r.player_count === 'number' && typeof r.won === 'boolean' && typeof r.turns === 'number';
};

const isEntry = (v: unknown): v is DailyEntry => {
    const e = v as DailyEntry;
    return !!e && Array.isArray(e.names) && e.names.every(n => typeof n === 'string')
        && typeof e.won === 'boolean' && typeof e.turns === 'number';
};

export const isDaily = (v: unknown): v is Daily => {
    const d = v as Daily;
    if (!d || typeof d.day !== 'string' || !Array.isArray(d.boards)) return false;
    if (!d.boards.every(b => !!b && typeof b.player_count === 'number' && Array.isArray(b.entries) && b.entries.every(isEntry))) return false;
    return d.mine === null || (!!d.mine && typeof d.mine.streak === 'number' && Array.isArray(d.mine.played) && d.mine.played.every(isResult));
};

/** How a scored challenge went, e.g. "Won in 34 turns". */
export const outcome = (r: { won: boolean; turns: number }): string =>
    `${r.won ? 'Won' : 'Lost'} in ${r.turns} turn${r.turns === 1 ? '' : 's'}`;

/** A UTC day as a readable date, e.g. "Mon, Dec 7". Anything else as given. */
export const dayLabel = (day: string, locale?: string): string => {
    const at = new Date(`${day}T12:00:00Z`);
    return Number.isNaN(at.getTime())
        ? day
        : at.toLocaleDateString(locale, { weekday: 'short', month: 'short', day: 'numeric', timeZone: 'UTC' });
};
