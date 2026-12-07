/**
 * replay.ts - loads a finished game's replay from
 * `GET /api/game/{id}/replay/{seed}` (king-killer-api/src/replay.rs).
 *
 * The seed travels as text: it is a 64-bit number JavaScript would round.
 * The server only answers once the game is over.
 *
 * Changes:
 * - 2026-12-07: Created, for replays.
 */
import { apiFetch, readApiErrorMessage } from './api';
import type { GameState } from './types';

/** The table after one move. `game.game_log` holds just that move's entries. */
export interface ReplayFrame {
    /** "deal" for the opening frame, else the move ("play_cards", "undo"...). */
    action: string;
    game: GameState;
}

export const fetchReplay = async (gameId: string, seed: string, signal?: AbortSignal): Promise<ReplayFrame[]> => {
    const res = await apiFetch(`/api/game/${encodeURIComponent(gameId)}/replay/${encodeURIComponent(seed)}`, { signal });
    if (!res.ok) throw new Error(await readApiErrorMessage(res, 'Could not load the replay.'));
    const body: unknown = await res.json();
    if (!isFrames(body)) throw new Error('The replay answered in an unexpected shape');
    return body;
};

// Checked before use (Standards 1.2): enough of each frame for the viewer.
export const isFrames = (v: unknown): v is ReplayFrame[] =>
    Array.isArray(v) && v.length > 0 && v.every(f => {
        const frame = f as ReplayFrame;
        return !!frame && typeof frame.action === 'string' && !!frame.game
            && Array.isArray(frame.game.players) && Array.isArray(frame.game.tavern_deck)
            && Array.isArray(frame.game.discard_pile) && Array.isArray(frame.game.castle_deck);
    });

/** Keeps a step inside the replay. */
export const clampStep = (step: number, frames: number): number => Math.max(0, Math.min(step, frames - 1));
