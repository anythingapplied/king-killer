/**
 * MyStats.tsx - this browser's own record: games and wins per table size,
 * win streaks and the latest games with who played them. Opened from the
 * main menu.
 *
 * Shows loading, error, no-profile and no-games states, and cancels its
 * request if it closes first (Standards 16.4).
 *
 * Changes:
 * - 2026-12-07: Each latest game has a replay button.
 * - 2026-12-05: Created.
 */
import React, { useEffect, useState } from 'react';
import Modal from './Modal';
import { fetchMyStats, shortDate, sizeLabel, totals, winPercent, type PlayerStats } from '../stats';

interface MyStatsProps {
    onClose: () => void;
    /** Opens one of the latest games' replay. */
    onReplay: (gameId: string, seed: string) => void;
}

type Load = { state: 'loading' } | { state: 'error'; message: string } | { state: 'ready'; stats: PlayerStats | null };

const Heading: React.FC<{ children: React.ReactNode }> = ({ children }) => (
    <h3 className="t-micro font-black uppercase tracking-widest text-slate-400">{children}</h3>
);

const Tile: React.FC<{ label: string; value: string | number; hint: string }> = ({ label, value, hint }) => (
    <div className="bg-slate-800/60 rounded-xl px-2 py-2 text-center" title={hint}>
        <div className="t-body font-black text-amber-300">{value}</div>
        <div className="t-micro text-slate-400 uppercase tracking-widest">{label}</div>
    </div>
);

const MyStats: React.FC<MyStatsProps> = ({ onClose, onReplay }) => {
    const [load, setLoad] = useState<Load>({ state: 'loading' });

    useEffect(() => {
        const controller = new AbortController();
        fetchMyStats(controller.signal)
            .then(stats => setLoad({ state: 'ready', stats }))
            .catch((error: unknown) => {
                if (controller.signal.aborted) return;
                setLoad({ state: 'error', message: error instanceof Error ? error.message : 'Could not load your stats.' });
            });
        return () => controller.abort();
    }, []);

    const stats = load.state === 'ready' ? load.stats : null;
    const all = stats ? totals(stats.by_size) : { games: 0, wins: 0 };

    return (
        <Modal title="My stats" onClose={onClose} testId="my-stats">
            {load.state === 'loading' && <p className="t-label text-slate-500 text-center py-6">Loading…</p>}
            {load.state === 'error' && <p role="alert" className="t-label text-red-300 text-center py-6">{load.message}</p>}
            {load.state === 'ready' && (!stats || all.games === 0) && (
                <p data-testid="my-stats-empty" className="t-label text-slate-400 text-center py-6">
                    No finished games yet. Win or lose a game and it shows up here.
                </p>
            )}
            {stats && all.games > 0 && (
                <>
                    <p className="t-label font-black text-slate-200 text-center">{stats.name}</p>
                    <div className="grid grid-cols-4 gap-1" data-testid="my-stats-summary">
                        <Tile label="Games" value={all.games} hint="Finished games, every table size" />
                        <Tile label="Win rate" value={winPercent(all)} hint={`${all.wins} won, ${all.games - all.wins} lost`} />
                        <Tile label="Streak" value={stats.current_streak} hint="Wins in a row, up to your latest game" />
                        <Tile label="Best" value={stats.best_streak} hint="Your longest run of wins" />
                    </div>

                    <Heading>By table size</Heading>
                    <ul className="flex flex-col gap-1">
                        {stats.by_size.map(r => (
                            <li key={r.player_count} className="flex items-center gap-2 bg-slate-800/60 rounded-xl px-3 py-1.5">
                                <span className="t-label font-black text-slate-200 flex-1">{sizeLabel(r.player_count)}</span>
                                <span className="t-micro text-slate-400">{r.wins}-{r.games - r.wins}</span>
                                <span className="t-label font-black text-amber-300 w-10 text-right">{winPercent(r)}</span>
                            </li>
                        ))}
                    </ul>

                    <Heading>Latest games</Heading>
                    <ol className="flex flex-col gap-1" data-testid="my-stats-recent">
                        {stats.recent.map((g, i) => (
                            <li key={`${g.finished_at}-${i}`} className="flex items-center gap-2 bg-slate-800/60 rounded-xl px-3 py-1.5">
                                <span className={`t-micro font-black uppercase w-9 shrink-0 ${g.won ? 'text-emerald-300' : 'text-red-300'}`}>{g.won ? 'Won' : 'Lost'}</span>
                                <span className="t-label text-slate-200 min-w-0 flex-1 truncate">
                                    {g.teammates.length ? `with ${g.teammates.join(', ')}` : sizeLabel(g.player_count)}
                                </span>
                                <span className="t-micro text-slate-500 shrink-0">{shortDate(g.finished_at)}</span>
                                <button
                                    onClick={() => onReplay(g.game_id, g.seed)}
                                    title="Watch the replay"
                                    aria-label="Watch the replay"
                                    data-testid="my-stats-replay"
                                    className="t-micro font-black bg-slate-700 hover:bg-slate-600 rounded-full border border-slate-600 px-2 py-0.5 shrink-0"
                                >
                                    ▶
                                </button>
                            </li>
                        ))}
                    </ol>
                </>
            )}
            <p className="t-micro text-slate-500 leading-relaxed">
                Only this device’s profile, and any device linked to it. Only you can see this page.
            </p>
        </Modal>
    );
};

export default MyStats;
