// Unit tests for daily.ts.
//
// Changes:
// - 2026-12-07: Created.
import { describe, expect, it } from 'vitest';
import { dayLabel, isDaily, outcome } from '../src/daily';

describe('daily helpers', () => {
    it('describes a result', () => {
        expect(outcome({ won: true, turns: 34 })).toBe('Won in 34 turns');
        expect(outcome({ won: false, turns: 1 })).toBe('Lost in 1 turn');
    });

    it('shows the UTC day as a date', () => {
        expect(dayLabel('2026-12-07', 'en-US')).toBe('Mon, Dec 7');
        expect(dayLabel('later')).toBe('later');
    });

    it('accepts the server shape and rejects others', () => {
        const good = { day: '2026-12-07', boards: [{ player_count: 1, entries: [{ names: ['Ann'], won: true, turns: 30 }] }], mine: null };
        expect(isDaily(good)).toBe(true);
        expect(isDaily({ ...good, mine: { played: [{ player_count: 1, won: true, turns: 30 }], streak: 2 } })).toBe(true);
        expect(isDaily({ ...good, mine: { played: [{ player_count: '1' }], streak: 2 } })).toBe(false);
        expect(isDaily({ ...good, boards: [{ player_count: 1, entries: [{ names: [1] }] }] })).toBe(false);
        expect(isDaily(null)).toBe(false);
    });
});
