/**
 * review.ts - loads a finished game's review, its best and worst move, from
 * `GET /api/game/{id}/review/{seed}` (king-killer-api/src/review.rs), and
 * words its moves.
 *
 * The first request starts the review and the server answers "working" until
 * it is done, so this asks again every so often, up to a limit.
 *
 * Changes:
 * - 2026-12-23: Created, for the play of the game.
 */
import { apiFetch, readApiErrorMessage } from './api';
import { logName } from './logStyles';
import type { Card, Player } from './types';

export type MoveKind = 'play' | 'yield' | 'discard' | 'next_player' | 'solo_jester';

export interface MoveMade {
    kind: MoveKind;
    /** The cards played or discarded; empty for the other kinds. */
    cards: Card[];
    /** For `next_player`: the seat chosen. */
    next_player: number | null;
    /** The table's chance of winning after it, in percent. */
    chance: number;
}

export interface JudgedMove {
    /** The replay step that shows it. */
    step: number;
    /** The seat that made it. */
    player: number;
    made: MoveMade;
    /** The best thing that player could have done instead. */
    other: MoveMade;
}

/** Either is null when no move stood out. */
export interface Review {
    best: JudgedMove | null;
    worst: JudgedMove | null;
}

const ASK_AGAIN_MS = 1_500;
/** Reviews usually take seconds; a queue of them can take longer. */
const GIVE_UP_MS = 90_000;

const KINDS: readonly string[] = ['play', 'yield', 'discard', 'next_player', 'solo_jester'] satisfies MoveKind[];

const isMade = (v: unknown): v is MoveMade => {
    const m = v as MoveMade;
    return !!m && KINDS.includes(m.kind) && Array.isArray(m.cards) && typeof m.chance === 'number';
};

const isJudged = (v: unknown): v is JudgedMove | null => {
    if (v === null) return true;
    const j = v as JudgedMove;
    return !!j && typeof j.step === 'number' && typeof j.player === 'number' && isMade(j.made) && isMade(j.other);
};

// Checked before use (Standards 1.2).
export const isReview = (v: unknown): v is Review =>
    !!v && typeof v === 'object' && 'best' in v && 'worst' in v && isJudged(v.best) && isJudged(v.worst);

/** Waits, or rejects at once if `signal` aborts. */
const pause = (ms: number, signal: AbortSignal): Promise<void> =>
    new Promise((resolve, reject) => {
        const stop = () => { clearTimeout(timer); reject(signal.reason); };
        const timer = setTimeout(() => { signal.removeEventListener('abort', stop); resolve(); }, ms);
        if (signal.aborted) stop();
        else signal.addEventListener('abort', stop, { once: true });
    });

export const fetchReview = async (gameId: string, seed: string, signal: AbortSignal): Promise<Review> => {
    const path = `/api/game/${encodeURIComponent(gameId)}/review/${encodeURIComponent(seed)}`;
    for (const giveUp = Date.now() + GIVE_UP_MS; Date.now() < giveUp;) {
        const res = await apiFetch(path, { signal });
        if (!res.ok) throw new Error(await readApiErrorMessage(res, 'Could not review this game.'));
        const body: unknown = await res.json();
        if (res.status !== 202) {
            if (!isReview(body)) throw new Error('The review answered in an unexpected shape');
            return body;
        }
        await pause(ASK_AGAIN_MS, signal);
    }
    throw new Error('The review is taking longer than usual. It will be in the replay later.');
};

/** What someone did: "played", "sent the turn to Ann"... Cards are shown beside it. */
export const pastTense = (move: MoveMade, player: number, players: Player[]): string => {
    switch (move.kind) {
        case 'play': return 'played';
        case 'yield': return 'yielded';
        case 'discard': return 'discarded';
        case 'solo_jester': return 'used a Jester';
        case 'next_player': return move.next_player === player ? 'kept the turn' : `sent the turn to ${logName(players, move.next_player)}`;
    }
};

/** What they could have done: "play", "send the turn to Ann"... */
export const toDo = (move: MoveMade, player: number, players: Player[]): string => {
    switch (move.kind) {
        case 'play': return 'play';
        case 'yield': return 'yield';
        case 'discard': return 'discard';
        case 'solo_jester': return 'use a Jester';
        case 'next_player': return move.next_player === player ? 'keep the turn' : `send the turn to ${logName(players, move.next_player)}`;
    }
};
