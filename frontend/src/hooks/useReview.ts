/**
 * useReview.ts - loads a finished game's review for a component, cancelling
 * if it closes first (Standards 16.4).
 *
 * Changes:
 * - 2026-12-23: Created, for the play of the game.
 */
import { useEffect, useState } from 'react';
import { fetchReview, type Review } from '../review';

export type ReviewLoad = { state: 'loading' } | { state: 'error'; message: string } | { state: 'ready'; review: Review };

export const useReview = (gameId: string, seed: string): ReviewLoad => {
    const [load, setLoad] = useState<ReviewLoad>({ state: 'loading' });
    useEffect(() => {
        const controller = new AbortController();
        fetchReview(gameId, seed, controller.signal)
            .then(review => setLoad({ state: 'ready', review }))
            .catch((error: unknown) => {
                if (controller.signal.aborted) return;
                setLoad({ state: 'error', message: error instanceof Error ? error.message : 'Could not review this game.' });
            });
        return () => controller.abort();
    }, [gameId, seed]);
    return load;
};
