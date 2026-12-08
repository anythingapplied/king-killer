/**
 * gameLogic.ts - Client copies of the server's combo and damage rules, used to grey out illegal cards.
 *
 * Changes:
 * - 2026-09-10: Created.
 * - 2026-12-08: Header added.
 */
// MIRRORS king-killer-core/src/lib.rs. These functions re-implement the server's
// rules so the UI can grey out illegal cards before anything is sent, but the
// server is the only authority — and it rejects bad actions *silently*, so a
// divergence here shows up as a click that does nothing rather than an error.
//
// Change these and `is_valid_combo` / `attack_value` / `calculate_attack_value`
// in lib.rs together. The pairs that must agree:
//   isSelectionValid  <-> GameState::is_valid_combo
//   getAttackValue    <-> Card::attack_value
//   calculateBlowDamage <-> GameState::calculate_attack_value + clubs doubling
import type { Card as CardType, Rank as RankType, Suit as SuitType, TurnPhase } from './types';

export const suitOrder: SuitType[] = ['Clubs', 'Hearts', 'Spades', 'Diamonds'];

/** Ordering value used to sort cards by suit then rank. */
export const getRankValue = (rank: RankType): number => {
    if (typeof rank === 'object') return rank.Number;
    if (rank === 'Ace') return 1;
    if (rank === 'Jack') return 11;
    if (rank === 'Queen') return 12;
    if (rank === 'King') return 13;
    if (rank === 'Joker') return 0;
    return 0;
};

/** Damage dealt (and value when discarding to suffer damage). */
export const getAttackValue = (card: CardType): number => {
    const rank = card.rank;
    if (typeof rank === 'object') return rank.Number;
    if (rank === 'Ace') return 1;
    if (rank === 'Jack') return 10;
    if (rank === 'Queen') return 15;
    if (rank === 'King') return 20;
    return 0;
};

/** Approximates the damage a set of played cards deals (clubs double unless immune). */
/**
 * Whether the enemy is immune to `suit` — the mirror of `Enemy::is_immune`.
 *
 * The rule was written out separately in three places (blow damage here, the
 * attack-button warning in the hook, the greyed card in HandArea), which is
 * three chances for the Jester clause to be forgotten in one of them.
 */
export const isSuitImmune = (
    suit: SuitType | null | undefined,
    enemy: { card: CardType; is_jester_active: boolean } | null | undefined,
): boolean => {
    if (!enemy || !suit || enemy.is_jester_active) return false;
    return enemy.card.suit === suit;
};

export const calculateBlowDamage = (cards: CardType[], enemy: { card: CardType; is_jester_active: boolean }): number => {
    const dmg = cards.reduce((sum, c) => sum + getAttackValue(c), 0);
    const clubsDoubled = cards.some(c => c.suit === 'Clubs');
    const clubsBlocked = isSuitImmune('Clubs', enemy);
    return clubsDoubled && !clubsBlocked ? dmg * 2 : dmg;
};

/** Whether adding `newCard` to the current selection is a legal play/discard. */
export const isSelectionValid = (newCard: CardType, currentSelection: CardType[], phase: TurnPhase): boolean => {
    const isJoker = (c: CardType) => c.rank === 'Joker';
    const isAce = (c: CardType) => c.rank === 'Ace';
    if (typeof phase === 'object' && 'AwaitingDiscard' in phase) {
        return currentSelection.reduce((sum, c) => sum + getAttackValue(c), 0) < (phase as { AwaitingDiscard: { damage_to_take: number } }).AwaitingDiscard.damage_to_take;
    }
    if (currentSelection.length === 0) return true;
    if (isJoker(newCard) || currentSelection.some(isJoker)) return false;
    if (currentSelection.some(isAce) || isAce(newCard)) return currentSelection.length === 1;
    // Rank is a nested object (e.g. { Number: 5 }) so compare by value.
    const allSameRank = currentSelection.every(c => getRankValue(c.rank) === getRankValue(newCard.rank));
    if (allSameRank) {
        const newTotal = currentSelection.reduce((sum, c) => sum + getAttackValue(c), 0) + getAttackValue(newCard);
        return newTotal <= 10 && currentSelection.length < 4;
    }
    return false;
};