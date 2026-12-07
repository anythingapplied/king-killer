/**
 * DailyChallenge.tsx - today's challenge: one deal per table size, the same
 * for everyone, resetting at midnight UTC. Shows each size's board, how this
 * player did, their streak, and starts a challenge table.
 *
 * Shows loading and error states and cancels its request if it closes
 * first (Standards 16.4). The rules (first finish counts, ranking) are the
 * server's: king-killer-api/src/daily.rs.
 *
 * Changes:
 * - 2026-12-07: Created.
 */
import React, { useEffect, useState } from 'react';
import Modal from './Modal';
import { dayLabel, fetchDaily, outcome, type Daily } from '../daily';
import { sizeLabel } from '../stats';

interface DailyChallengeProps {
    onClose: () => void;
    /** Starts today's deal for `players` (a room the player can share). */
    onPlay: (players: number) => void;
    /** The tab to open on. */
    initialPlayerCount?: number;
}

type Load = { state: 'loading' } | { state: 'error'; message: string } | { state: 'ready'; daily: Daily };

const DailyChallenge: React.FC<DailyChallengeProps> = ({ onClose, onPlay, initialPlayerCount = 1 }) => {
    const [load, setLoad] = useState<Load>({ state: 'loading' });
    const [players, setPlayers] = useState(initialPlayerCount);

    useEffect(() => {
        const controller = new AbortController();
        fetchDaily(controller.signal)
            .then(daily => setLoad({ state: 'ready', daily }))
            .catch((error: unknown) => {
                if (controller.signal.aborted) return;
                setLoad({ state: 'error', message: error instanceof Error ? error.message : "Could not load today's challenge." });
            });
        return () => controller.abort();
    }, []);

    const daily = load.state === 'ready' ? load.daily : null;
    const board = daily?.boards.find(b => b.player_count === players);
    const mine = daily?.mine?.played.find(p => p.player_count === players);

    return (
        <Modal title="Daily challenge" onClose={onClose} testId="daily">
            {load.state === 'loading' && <p className="t-label text-slate-500 text-center py-6">Loading…</p>}
            {load.state === 'error' && <p role="alert" className="t-label text-red-300 text-center py-6">{load.message}</p>}
            {daily && (
                <>
                    <div className="flex items-center justify-between gap-2">
                        <p className="t-label font-black text-slate-200" data-testid="daily-day">{dayLabel(daily.day)}</p>
                        {daily.mine && (
                            <p className="t-micro text-amber-300 font-black uppercase tracking-widest" title="Days in a row with a challenge played" data-testid="daily-streak">
                                🔥 {daily.mine.streak} day{daily.mine.streak === 1 ? '' : 's'}
                            </p>
                        )}
                    </div>

                    <div role="tablist" aria-label="Table size" className="grid grid-cols-4 gap-1">
                        {[1, 2, 3, 4].map(n => (
                            <button
                                key={n}
                                role="tab"
                                aria-selected={players === n}
                                onClick={() => setPlayers(n)}
                                className={`t-micro font-black uppercase rounded-full py-1.5 border ${players === n ? 'bg-blue-600 border-blue-400 text-white' : 'bg-slate-800 border-slate-700 text-slate-400 hover:bg-slate-700'}`}
                            >
                                {sizeLabel(n)}
                            </button>
                        ))}
                    </div>

                    {mine ? (
                        <p data-testid="daily-mine" className={`t-label font-black text-center rounded-xl py-2 ${mine.won ? 'bg-emerald-950/60 text-emerald-300' : 'bg-red-950/60 text-red-300'}`}>
                            You {outcome(mine).toLowerCase()} today
                        </p>
                    ) : (
                        <button
                            onClick={() => onPlay(players)}
                            data-testid="daily-play"
                            className="t-label w-full bg-blue-600 hover:bg-blue-500 text-white font-black py-3 rounded-2xl uppercase tracking-widest"
                        >
                            {players === 1 ? "Play today's deal" : `Start a ${players}-player table`}
                        </button>
                    )}

                    <section className="flex flex-col gap-1" data-testid="daily-board">
                        <h3 className="t-micro font-black uppercase tracking-widest text-slate-400">Today's best</h3>
                        {!board || board.entries.length === 0 ? (
                            <p className="t-label text-slate-500 py-2">Nobody has finished this one yet.</p>
                        ) : (
                            <ol className="flex flex-col gap-1">
                                {board.entries.map((entry, i) => (
                                    <li key={`${entry.names.join('+')}-${i}`} className="flex items-center gap-2 bg-slate-800/60 rounded-xl px-3 py-1.5">
                                        <span className="t-micro font-mono text-slate-500 w-5 text-right shrink-0">{i + 1}</span>
                                        <span className="t-label font-black text-slate-200 min-w-0 flex-1 truncate">{entry.names.join(' + ')}</span>
                                        <span className={`t-micro font-black shrink-0 ${entry.won ? 'text-emerald-300' : 'text-red-300'}`}>{outcome(entry)}</span>
                                    </li>
                                ))}
                            </ol>
                        )}
                    </section>

                    <p className="t-micro text-slate-500 leading-relaxed text-left">
                        Everyone gets the same deal for each table size, new every day at midnight UTC. Only your
                        first finish of each size counts, and a table counts only if nobody at it has finished that
                        size today. Wins rank first, then the fewest turns. Replays of today's deals open tomorrow.
                    </p>
                </>
            )}
        </Modal>
    );
};

export default DailyChallenge;
