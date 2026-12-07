// Unit tests for stats.ts.
//
// Changes:
// - 2026-12-05: Created.
import { describe, expect, it } from 'vitest';
import { isStats, shortDate, sizeLabel, totals, winPercent } from '../src/stats';

describe('stats helpers', () => {
    it('shows a win rate, or a dash with no games', () => {
        expect(winPercent({ games: 3, wins: 2 })).toBe('67%');
        expect(winPercent({ games: 0, wins: 0 })).toBe('-');
    });

    it('adds up every table size', () => {
        expect(totals([{ player_count: 1, games: 3, wins: 2 }, { player_count: 4, games: 2, wins: 0 }])).toEqual({ games: 5, wins: 2 });
        expect(totals([])).toEqual({ games: 0, wins: 0 });
    });

    it('reads a server UTC time as a local date', () => {
        expect(shortDate('2026-12-03 12:00:00', 'en-US')).toBe('Dec 3');
        expect(shortDate('not a date')).toBe('not a date');
    });

    it('labels table sizes', () => {
        expect(sizeLabel(1)).toBe('Solo');
        expect(sizeLabel(3)).toBe('3 players');
    });

    it('rejects an answer in the wrong shape', () => {
        const good = { name: 'Ann', by_size: [], current_streak: 0, best_streak: 0, recent: [] };
        expect(isStats(good)).toBe(true);
        expect(isStats({ ...good, recent: [{ finished_at: 1 }] })).toBe(false);
        const game = { game_id: 'R1', seed: '1', finished_at: '2026-12-03 12:00:00', player_count: 1, won: true, teammates: [] };
        expect(isStats({ ...good, recent: [game] })).toBe(true);
        expect(isStats({ ...good, recent: [{ ...game, seed: 1 }] })).toBe(false);
        expect(isStats({ ...good, name: undefined })).toBe(false);
    });
});
