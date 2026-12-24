/**
 * PlayOfTheGame.tsx - the review on the game-over card: loads it, and opens
 * the replay at a move.
 *
 * Changes:
 * - 2026-12-23: Created.
 */
import React from 'react';
import { useReview } from '../hooks/useReview';
import { ReviewPanel } from './ReviewPanel';
import type { Player } from '../types';

interface PlayOfTheGameProps {
    gameId: string;
    seed: string;
    players: Player[];
    /** Opens the replay at a step. */
    onWatch: (step: number) => void;
}

const PlayOfTheGame: React.FC<PlayOfTheGameProps> = ({ gameId, seed, players, onWatch }) => {
    const load = useReview(gameId, seed);
    return (
        <div className="mb-4 sm:mb-6">
            <ReviewPanel load={load} players={players} onWatch={onWatch} />
        </div>
    );
};

export default PlayOfTheGame;
