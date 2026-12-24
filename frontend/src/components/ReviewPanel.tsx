/**
 * ReviewPanel.tsx - a finished game's best and worst move, with what each did
 * to the table's chance of winning. Used on the game-over card and in the
 * replay.
 *
 * Changes:
 * - 2026-12-23: Created, for the play of the game.
 */
import React from 'react';
import Card from '../Card';
import { logName } from '../logStyles';
import { pastTense, toDo, type JudgedMove, type MoveMade } from '../review';
import type { ReviewLoad } from '../hooks/useReview';
import type { Player } from '../types';

const STYLES = {
    best: { title: '⭐ Play of the game', tone: 'text-amber-300', border: 'border-amber-500/60', other: 'Next best' },
    worst: { title: '💥 Worst move', tone: 'text-red-300', border: 'border-red-500/50', other: 'Better' },
} as const;

/** What the percentages mean; shown on hover and explained under How to play. */
const CHANCE_HINT = 'The table’s chance of winning after the move, with good play from there on, judged on what the player could see';

const Cards: React.FC<{ move: MoveMade }> = ({ move }) => (
    <>{move.cards.map(card => <Card key={card.id} card={card} className="w-7 shadow" />)}</>
);

interface VerdictCardProps {
    kind: 'best' | 'worst';
    move: JudgedMove;
    players: Player[];
    /** Shows a Watch button that opens the replay at this move. */
    onWatch?: (step: number) => void;
}

export const VerdictCard: React.FC<VerdictCardProps> = ({ kind, move, players, onWatch }) => {
    const style = STYLES[kind];
    return (
        <section data-testid={`review-${kind}`} className={`bg-black/30 rounded-2xl border ${style.border} px-3 py-2 flex flex-col gap-1.5 text-left`}>
            <div className="flex items-center justify-between gap-2">
                <h3 className={`t-label font-black ${style.tone}`}>{style.title}</h3>
                {onWatch && (
                    <button
                        onClick={() => onWatch(move.step)}
                        title="Watch this move in the replay"
                        data-testid={`review-${kind}-watch`}
                        className="t-micro font-black bg-slate-700 hover:bg-slate-600 text-slate-200 rounded-full border border-slate-600 px-2.5 py-1 shrink-0"
                    >
                        ▶ Watch
                    </button>
                )}
            </div>
            <div className="flex items-center gap-1.5 flex-wrap">
                <span className="t-label text-slate-200">
                    <b>{logName(players, move.player)}</b> {pastTense(move.made, move.player, players)}
                </span>
                <Cards move={move.made} />
                <span className={`t-label font-black ml-auto ${style.tone}`} title={CHANCE_HINT}>{move.made.chance}% to win</span>
            </div>
            <div className="flex items-center gap-1.5 flex-wrap text-slate-400">
                <span className="t-micro">{style.other}: {toDo(move.other, move.player, players)}</span>
                <Cards move={move.other} />
                <span className="t-micro font-black ml-auto" title={CHANCE_HINT}>{move.other.chance}%</span>
            </div>
        </section>
    );
};

interface ReviewPanelProps {
    load: ReviewLoad;
    players: Player[];
    onWatch: (step: number) => void;
}

export const ReviewPanel: React.FC<ReviewPanelProps> = ({ load, players, onWatch }) => (
    <div className="flex flex-col gap-2" aria-live="polite" data-testid="review">
        {/* As tall as a typical review, so the buttons below don't jump when it arrives. */}
        {load.state === 'loading' && (
            <div className="min-h-[14rem] rounded-2xl border border-slate-700 bg-black/20 flex items-center justify-center" data-testid="review-loading">
                <p className="t-micro text-slate-400 animate-pulse">Finding the play of the game…</p>
            </div>
        )}
        {load.state === 'error' && <p className="t-micro text-slate-400 text-center py-2">{load.message}</p>}
        {load.state === 'ready' && (
            <>
                {load.review.best && <VerdictCard kind="best" move={load.review.best} players={players} onWatch={onWatch} />}
                {load.review.worst && <VerdictCard kind="worst" move={load.review.worst} players={players} onWatch={onWatch} />}
                {!load.review.best && !load.review.worst && (
                    <p className="t-micro text-slate-400 text-center py-2">No single move stood out in this game.</p>
                )}
            </>
        )}
    </div>
);
