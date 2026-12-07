/**
 * logStyles.ts - how each kind of game-log entry is worded and coloured,
 * shared by the game log and the replay viewer so they read the same.
 *
 * Changes:
 * - 2026-12-07: Moved out of GameLog.tsx for the replay viewer.
 */
import type { LogEntry, Player } from './types';

/** Verb and colour for each kind of entry. */
export const LOG_STYLES: Record<LogEntry['kind'], { verb: string; tone: string }> = {
    Played: { verb: 'played', tone: 'text-blue-300' },
    Yielded: { verb: 'yielded', tone: 'text-amber-400' },
    Discarded: { verb: 'discarded', tone: 'text-red-300' },
    Jester: { verb: 'burned a Jester', tone: 'text-purple-300' },
    EnemyDefeated: { verb: 'Enemy defeated', tone: 'text-green-400' },
    EnemyRevealed: { verb: 'Enemy revealed', tone: 'text-slate-400' },
    Undone: { verb: 'took back a move', tone: 'text-slate-400 italic' },
};

/** The name to show for a log entry's player, or null for a table event. */
export const logName = (players: Player[], i: number | null): string | null =>
    i === null ? null : players[i]?.name || `Player ${i + 1}`;
