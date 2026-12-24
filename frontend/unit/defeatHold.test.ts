// Unit tests for defeatHold.ts.
//
// Changes:
// - 2026-12-23: Created.
import { describe, expect, it } from 'vitest';
import { allowedDuringHold, boardUpdate } from '../src/defeatHold';
import type { GameState, LogKind } from '../src/types';

const state = (enemy: number | null, { seed = 1, log = ['Played'] as LogKind[] } = {}) => ({
    seed,
    active_enemy: enemy === null ? null : { card: { id: enemy } },
    game_log: log.map(kind => ({ kind, player: 0, cards: [] })),
}) as unknown as GameState;

describe('boardUpdate', () => {
    it('shows an ordinary move, and the first state of all, at once', () => {
        expect(boardUpdate(null, state(1), false)).toBe('show');
        expect(boardUpdate(state(1), state(1), false)).toBe('show');
    });

    it('holds when the enemy changes or the last one falls', () => {
        expect(boardUpdate(state(1), state(2), false)).toBe('hold');
        expect(boardUpdate(state(1), state(null), false)).toBe('hold-final');
        expect(boardUpdate(state(null), state(null), false)).toBe('show');
    });

    it('lets a hold run on when more states arrive, whatever they show', () => {
        // The board still shows enemy 1, so each of these looks like a kill.
        for (const next of [state(2), state(3), state(null), state(1)]) {
            expect(boardUpdate(state(1), next, true)).toBe('wait');
        }
    });

    it('lets a new deal or an undo cut a hold short', () => {
        expect(boardUpdate(state(1), state(2, { seed: 9 }), true)).toBe('new-deal');
        expect(boardUpdate(state(1), state(2, { log: ['Played', 'EnemyDefeated', 'Undone'] }), true)).toBe('undo');
    });
});

describe('allowedDuringHold', () => {
    it('stops every move and lets the table keep talking', () => {
        for (const type of ['PlayCards', 'Yield', 'DiscardCards', 'ChooseNextPlayer', 'UseSoloJester', 'Undo'] as const) {
            expect(allowedDuringHold(type), type).toBe(false);
        }
        for (const type of ['SendChat', 'SetName', 'NewGame', 'Reset'] as const) {
            expect(allowedDuringHold(type), type).toBe(true);
        }
    });
});
