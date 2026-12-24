// Unit tests for review.ts.
//
// Changes:
// - 2026-12-23: Created.
import { afterEach, describe, expect, it, vi } from 'vitest';
import { fetchReview, isReview, pastTense, toDo, type MoveMade } from '../src/review';
import type { Player } from '../src/types';

const players = [{ id: 0, name: 'Ann', hand: [] }, { id: 1, name: '', hand: [] }] as Player[];
const move = (over: Partial<MoveMade> = {}): MoveMade => ({ kind: 'yield', cards: [], next_player: null, chance: 40, ...over });
const judged = { step: 3, player: 0, made: move(), other: move({ kind: 'play', chance: 60 }) };

describe('wording a move', () => {
    it('covers every kind', () => {
        expect(pastTense(move({ kind: 'play' }), 0, players)).toBe('played');
        expect(toDo(move({ kind: 'solo_jester' }), 0, players)).toBe('use a Jester');
        expect(pastTense(move({ kind: 'next_player', next_player: 1 }), 0, players)).toBe('sent the turn to Player 2');
        expect(toDo(move({ kind: 'next_player', next_player: 0 }), 1, players)).toBe('send the turn to Ann');
        expect(pastTense(move({ kind: 'next_player', next_player: 0 }), 0, players)).toBe('kept the turn');
    });
});

describe('isReview', () => {
    it('accepts the server shape and rejects others', () => {
        expect(isReview({ status: 'ready', best: null, worst: judged })).toBe(true);
        expect(isReview({ status: 'ready', best: null, worst: null })).toBe(true);
        expect(isReview({ status: 'working' })).toBe(false);
        expect(isReview({ best: null, worst: { ...judged, made: move({ kind: 'cheat' as never }) } })).toBe(false);
        expect(isReview(null)).toBe(false);
    });
});

describe('fetchReview', () => {
    afterEach(() => { vi.useRealTimers(); vi.unstubAllGlobals(); });
    const answer = (status: number, body: unknown) => new Response(JSON.stringify(body), { status });

    it('asks again until the review is ready', async () => {
        vi.useFakeTimers();
        const ready = { status: 'ready', best: null, worst: judged };
        const fetchMock = vi.fn()
            .mockImplementationOnce(async () => answer(202, { status: 'working' }))
            .mockImplementationOnce(async () => answer(202, { status: 'working' }))
            .mockImplementationOnce(async () => answer(200, ready));
        vi.stubGlobal('fetch', fetchMock);
        const review = fetchReview('ABC123', '42', new AbortController().signal);
        await vi.advanceTimersByTimeAsync(10_000);
        await expect(review).resolves.toEqual(ready);
        expect(fetchMock).toHaveBeenCalledTimes(3);
        expect(String(fetchMock.mock.calls[0][0])).toBe('/api/game/ABC123/review/42');
    });

    it('gives up after a while instead of asking forever', async () => {
        vi.useFakeTimers();
        vi.stubGlobal('fetch', vi.fn(async () => answer(202, { status: 'working' })));
        const review = expect(fetchReview('ABC123', '42', new AbortController().signal)).rejects.toThrow('longer than usual');
        await vi.advanceTimersByTimeAsync(120_000);
        await review;
    });

    it('passes on the reason a game has no review, and stops when cancelled', async () => {
        vi.stubGlobal('fetch', vi.fn(async () => answer(410, { message: 'This game was played under older rules' })));
        await expect(fetchReview('ABC123', '42', new AbortController().signal)).rejects.toThrow('older rules');

        vi.stubGlobal('fetch', vi.fn(async () => answer(202, { status: 'working' })));
        const controller = new AbortController();
        const review = expect(fetchReview('ABC123', '42', controller.signal)).rejects.toBeTruthy();
        controller.abort();
        await review;
    });
});
