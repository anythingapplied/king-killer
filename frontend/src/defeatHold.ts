/**
 * defeatHold.ts - the rules for the moment after a kill, when the board stays
 * on the beaten enemy so the table can see the blow before the next one steps
 * up. The server is already past it, so what the board shows is out of date.
 *
 * Changes:
 * - 2026-12-23: Created. Taps during the hold could play a card the player
 *   didn't pick, and any state that arrived restarted the hold.
 */
import type { GameAction, GameState } from './types';
import { arrivedByUndo } from './undo';

/**
 * What a new server state does to the board:
 * - `show`: put it up at once.
 * - `new-deal`: put it up at once; it replaces the game.
 * - `undo`: put it up at once, and say who took a move back.
 * - `hold`: an enemy fell and another steps up; hold, then fly its card away.
 * - `hold-final`: the last King fell; hold, then show the win.
 * - `wait`: a hold is already on. It ends on time, on the newest state.
 */
export type BoardUpdate = 'show' | 'new-deal' | 'undo' | 'hold' | 'hold-final' | 'wait';

/** `board` is what the page shows now, which during a hold is the state before the kill. */
export const boardUpdate = (board: GameState | null, next: GameState, holding: boolean): BoardUpdate => {
    if (!board) return 'show';
    if (next.seed !== board.seed) return 'new-deal';
    if (arrivedByUndo(board, next)) return 'undo';
    // Before the enemy checks: against a held board every state looks like a kill.
    if (holding) return 'wait';
    if (!board.active_enemy) return 'show';
    if (!next.active_enemy) return 'hold-final';
    return board.active_enemy.card.id === next.active_enemy.card.id ? 'show' : 'hold';
};

/** Actions that don't depend on the cards or the turn the board shows. */
const SAFE_DURING_HOLD: readonly GameAction['type'][] = ['SendChat', 'SetName', 'NewGame', 'Reset'];

/**
 * Whether an action may be sent while the board holds a defeat. Cards are sent
 * by their place in the hand, and the hand on the server has already changed,
 * so a move made now would land on the wrong card.
 */
export const allowedDuringHold = (type: GameAction['type']): boolean => SAFE_DURING_HOLD.includes(type);
