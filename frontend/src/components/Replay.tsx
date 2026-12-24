/**
 * Replay.tsx - steps through a finished game move by move, with every hand
 * face up. Opened from the game-over card and from My stats.
 *
 * Shows loading and error states (an older game may not have a replay) and
 * cancels its request if it closes first (Standards 16.4). Arrow keys step;
 * Play runs it on its own.
 *
 * Changes:
 * - 2026-12-23: Shows the play of the game and the worst move, and can open on
 *   a given move.
 * - 2026-12-07: Created.
 */
import React, { useEffect, useState } from 'react';
import Modal from './Modal';
import Card from '../Card';
import { clampStep, fetchReplay, type ReplayFrame } from '../replay';
import { LOG_STYLES, logName } from '../logStyles';
import { useReview } from '../hooks/useReview';
import { ReviewPanel, VerdictCard } from './ReviewPanel';

interface ReplayProps {
    gameId: string;
    seed: string;
    /** The move to open on; the deal if left out. */
    startAt?: number;
    onClose: () => void;
}

/** How long Play shows each move. */
const PLAY_MS = 1200;

type Load = { state: 'loading' } | { state: 'error'; message: string } | { state: 'ready'; frames: ReplayFrame[] };

const statusText = (frame: ReplayFrame): string | null => {
    const status = frame.game.status;
    if (status === 'Won') return 'Victory - every royal defeated';
    if (typeof status === 'object' && 'Lost' in status) return `Defeated: ${status.Lost}`;
    return null;
};

const ControlButton: React.FC<{ label: string; title: string; onClick: () => void; disabled?: boolean; testId?: string }> = ({ label, title, onClick, disabled, testId }) => (
    <button
        onClick={onClick}
        disabled={disabled}
        title={title}
        aria-label={title}
        data-testid={testId}
        className="t-label font-black bg-slate-700 hover:bg-slate-600 disabled:opacity-40 rounded-full border border-slate-600 px-3 py-1.5"
    >
        {label}
    </button>
);

const Replay: React.FC<ReplayProps> = ({ gameId, seed, startAt = 0, onClose }) => {
    const [load, setLoad] = useState<Load>({ state: 'loading' });
    const [step, setStep] = useState(startAt);
    const review = useReview(gameId, seed);
    const [playing, setPlaying] = useState(false);
    const count = load.state === 'ready' ? load.frames.length : 0;

    useEffect(() => {
        const controller = new AbortController();
        fetchReplay(gameId, seed, controller.signal)
            .then(frames => {
                setStep(s => clampStep(s, frames.length));
                setLoad({ state: 'ready', frames });
            })
            .catch((error: unknown) => {
                if (controller.signal.aborted) return;
                setLoad({ state: 'error', message: error instanceof Error ? error.message : 'Could not load the replay.' });
            });
        return () => controller.abort();
    }, [gameId, seed]);

    // Play: one move at a time. It stops by itself at the last move.
    const running = playing && step < count - 1;
    useEffect(() => {
        if (!running) return;
        const timer = window.setTimeout(() => setStep(s => clampStep(s + 1, count)), PLAY_MS);
        return () => window.clearTimeout(timer);
    }, [running, step, count]);

    // Arrow keys step through it.
    useEffect(() => {
        if (count === 0) return;
        const onKey = (e: KeyboardEvent) => {
            if (e.key === 'ArrowRight') { setPlaying(false); setStep(s => clampStep(s + 1, count)); }
            if (e.key === 'ArrowLeft') { setPlaying(false); setStep(s => clampStep(s - 1, count)); }
        };
        window.addEventListener('keydown', onKey);
        return () => window.removeEventListener('keydown', onKey);
    }, [count]);

    const go = (to: number) => { setPlaying(false); setStep(clampStep(to, count)); };

    if (load.state !== 'ready') {
        return (
            <Modal title="Replay" onClose={onClose} testId="replay">
                {load.state === 'loading'
                    ? <p className="t-label text-slate-500 text-center py-6">Loading…</p>
                    : <p role="alert" className="t-label text-red-300 text-center py-6">{load.message}</p>}
            </Modal>
        );
    }

    const frame = load.frames[step];
    const game = frame.game;
    const enemy = game.active_enemy;
    const ended = statusText(frame);
    const entries = game.game_log ?? [];
    const { best, worst } = review.state === 'ready' ? review.review : { best: null, worst: null };

    return (
        <Modal
            title="Replay"
            onClose={onClose}
            testId="replay"
            footer={
                <div className="flex flex-col gap-2 px-4 py-3 border-t border-slate-700 flex-shrink-0">
                    <input
                        type="range"
                        min={0}
                        max={count - 1}
                        value={step}
                        onChange={e => go(Number(e.target.value))}
                        aria-label="Move"
                        className="w-full"
                    />
                    <div className="flex items-center justify-center gap-2">
                        <ControlButton label="⏮" title="First move" onClick={() => go(0)} disabled={step === 0} />
                        <ControlButton label="◀" title="Previous move" onClick={() => go(step - 1)} disabled={step === 0} testId="replay-prev" />
                        <ControlButton
                            label={running ? '⏸' : '▶'}
                            title={running ? 'Pause' : 'Play'}
                            onClick={() => {
                                if (running) { setPlaying(false); return; }
                                if (step >= count - 1) setStep(0); // from the top again
                                setPlaying(true);
                            }}
                            testId="replay-play"
                        />
                        <ControlButton label="▶|" title="Next move" onClick={() => go(step + 1)} disabled={step >= count - 1} testId="replay-next" />
                        <ControlButton label="⏭" title="Last move" onClick={() => go(count - 1)} disabled={step >= count - 1} testId="replay-last" />
                    </div>
                </div>
            }
        >
            <p className="t-micro text-slate-400 uppercase tracking-widest text-center" data-testid="replay-step">
                {step === 0 ? 'The deal' : `Move ${step} of ${count - 1}`}
            </p>

            {/* The whole review with the deal, then each move's verdict when it comes up. */}
            {step === 0 && <ReviewPanel load={review} players={game.players} onWatch={go} />}
            {best && step === best.step && <VerdictCard kind="best" move={best} players={game.players} />}
            {worst && step === worst.step && <VerdictCard kind="worst" move={worst} players={game.players} />}

            <div className="flex flex-col gap-1 min-h-[2.5rem]" data-testid="replay-events">
                {entries.map((entry, i) => {
                    const style = LOG_STYLES[entry.kind];
                    const who = logName(game.players, entry.player);
                    return (
                        <div key={i} className="flex items-center gap-2">
                            <span className={`t-label font-black ${style.tone}`}>
                                {who ? <span className="text-slate-300">{who} </span> : null}
                                {style.verb}
                            </span>
                            <div className="flex gap-0.5 flex-wrap ml-auto">
                                {entry.cards.map(c => <Card key={c.id} card={c} className="w-6 shadow" />)}
                            </div>
                        </div>
                    );
                })}
            </div>

            {ended && step === count - 1 && (
                <p data-testid="replay-result" className="t-label font-black text-center text-amber-300 bg-black/30 rounded-xl py-2">{ended}</p>
            )}

            <section className="flex items-center gap-3 bg-slate-800/60 rounded-xl p-2">
                {enemy ? <Card card={enemy.card} className="w-14 shrink-0 shadow" /> : <div className="w-14" />}
                <div className="flex flex-col gap-0.5 min-w-0">
                    <span className="t-label font-black text-slate-200">
                        {enemy ? `${enemy.current_health} / ${enemy.max_health} health` : 'No enemy'}
                    </span>
                    {enemy && (
                        <span className="t-micro text-slate-400">
                            Attacks for {Math.max(0, enemy.base_attack - game.shield_value)}
                            {game.shield_value > 0 ? ` (shield ${game.shield_value})` : ''}
                        </span>
                    )}
                    <span className="t-micro text-slate-500">
                        Tavern {game.tavern_deck.length} · Discard {game.discard_pile.length} · Castle {game.castle_deck.length}
                    </span>
                </div>
                {game.played_cards.length > 0 && (
                    <div className="flex gap-0.5 flex-wrap ml-auto justify-end" title="Played against this enemy">
                        {game.played_cards.map(c => <Card key={c.id} card={c} className="w-6" />)}
                    </div>
                )}
            </section>

            <ul className="flex flex-col gap-1" data-testid="replay-hands">
                {game.players.map((player, i) => (
                    <li key={i} className={`rounded-xl px-2 py-1.5 border ${i === game.current_player_index && !ended ? 'border-blue-500 bg-blue-950/40' : 'border-transparent bg-slate-800/60'}`}>
                        <div className="t-micro font-black text-slate-300 mb-1">
                            {logName(game.players, i)}{i === game.current_player_index && !ended ? ' - to play' : ''}
                        </div>
                        <div className="flex gap-0.5 flex-wrap">
                            {player.hand.length === 0
                                ? <span className="t-micro text-slate-500">No cards</span>
                                : player.hand.map(c => <Card key={c.id} card={c} className="w-7" />)}
                        </div>
                    </li>
                ))}
            </ul>
        </Modal>
    );
};

export default Replay;
