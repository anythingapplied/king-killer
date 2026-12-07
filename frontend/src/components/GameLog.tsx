/**
 * GameLog.tsx - the running game log, newest first.
 *
 * Changes:
 * - 2026-12-07: Entry wording moved to logStyles.ts, shared with replays.
 */
import React from 'react';
import type { GameState } from '../types';
import { LOG_STYLES, logName } from '../logStyles';
import Card from '../Card';
import Modal from './Modal';

interface GameLogProps {
    gameState: GameState;
    onClose: () => void;
    /** Beside the board rather than over it; see Modal. */
    docked?: boolean;
}

const GameLog: React.FC<GameLogProps> = ({ gameState, onClose, docked }) => {
    const log = gameState.game_log ?? [];
    const name = (i: number | null) => logName(gameState.players, i);

    return (
        <Modal title="Game Log" onClose={onClose} testId="game-log" docked={docked}>
            {log.length === 0 ? (
                <p className="t-label text-slate-500 text-center py-6">Nothing has happened yet.</p>
            ) : (
                log.slice().reverse().map((entry, i) => {
                    const style = LOG_STYLES[entry.kind];
                    const who = name(entry.player);
                    return (
                        <div key={log.length - 1 - i} className="flex items-center gap-2 border-b border-white/5 pb-2 last:border-0">
                            <span className="t-micro text-slate-600 font-mono w-6 shrink-0 text-right">{log.length - i}</span>
                            <span className={`t-label font-black ${style.tone} min-w-0`}>
                                {who ? <span className="text-slate-300">{who} </span> : null}
                                {style.verb}
                            </span>
                            {entry.cards.length > 0 && (
                                <div className="flex gap-0.5 flex-wrap ml-auto">
                                    {entry.cards.map(c => <Card key={c.id} card={c} className="w-5 sm:w-6 shadow" />)}
                                </div>
                            )}
                        </div>
                    );
                })
            )}
        </Modal>
    );
};

export default GameLog;
