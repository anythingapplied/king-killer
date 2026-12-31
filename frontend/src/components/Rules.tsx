/**
 * Rules.tsx - how to play, in plain words, for anyone arriving from a shared
 * link. Opened from the main menu and from the "?" button in a game.
 *
 * Every number here is what the rules engine enforces
 * (king-killer-core/src/lib.rs): enemy health and attack, hand limits, Jester
 * counts, set totals. Change them together.
 *
 * Changes:
 * - 2026-12-05: Created.
 * - 2026-12-08: A solo hand always opens with a Diamond.
 * - 2026-12-23: The play of the game and the worst move.
 * - 2026-12-30: Jester moves are left out of the play of the game and the worst move.
 */
import React from 'react';
import Modal from './Modal';

interface RulesProps {
    onClose: () => void;
}

const Section: React.FC<{ title: string; children: React.ReactNode }> = ({ title, children }) => (
    <section className="flex flex-col gap-1.5 text-left">
        <h3 className="t-micro font-black uppercase tracking-widest text-amber-300">{title}</h3>
        <div className="t-label text-slate-300 leading-relaxed flex flex-col gap-1.5">{children}</div>
    </section>
);

const SUITS: [string, string, string][] = [
    ['♥', 'Hearts', 'Shuffle that many cards from the discard pile back under the Tavern deck.'],
    ['♦', 'Diamonds', 'Draw that many cards, shared round the table starting with you (no one goes over their hand limit).'],
    ['♣', 'Clubs', 'Double damage: the play hits for twice its value.'],
    ['♠', 'Spades', 'Shield: the enemy’s attack is reduced by that much, for the rest of this enemy.'],
];

const Rules: React.FC<RulesProps> = ({ onClose }) => (
    <Modal title="How to play" onClose={onClose} testId="rules">
        <Section title="The goal">
            <p>
                Work together to defeat all twelve royals in the castle: four Jacks, then four Queens, then four
                Kings. Beat the last King and everyone wins. If a player can’t survive an attack, everyone loses.
            </p>
        </Section>

        <Section title="Enemies">
            <ul className="flex flex-col gap-0.5">
                <li><b>Jack</b>: 20 health, attacks for 10</li>
                <li><b>Queen</b>: 30 health, attacks for 15</li>
                <li><b>King</b>: 40 health, attacks for 20</li>
            </ul>
            <p>
                Each enemy is <b>immune to its own suit</b>: that suit’s power does nothing against it, though the
                cards still do damage.
            </p>
        </Section>

        <Section title="Your turn">
            <ol className="list-decimal pl-5 flex flex-col gap-1">
                <li>
                    <b>Play</b> a card from your hand, or <b>yield</b> and play nothing. You can’t yield if everyone
                    else yielded on their last turn, and solo play has no yield.
                </li>
                <li>
                    <b>Suit power</b>: each suit in the play uses the play’s total value, unless the enemy is immune
                    to it.
                </li>
                <li>
                    <b>Damage</b>: the play hits the enemy for its total value. Reach its health and it’s defeated:
                    hit it exactly and it goes face down on top of the Tavern deck, ready to draw; overkill sends it
                    to the discard pile. The next enemy steps up, and the same player goes again.
                </li>
                <li>
                    <b>Survive</b>: if the enemy still stands, it attacks you. Discard cards whose values add up to
                    at least its attack (less any Spades shield). If your whole hand isn’t enough, the table loses.
                </li>
            </ol>
        </Section>

        <Section title="Suit powers">
            <ul className="flex flex-col gap-1">
                {SUITS.map(([symbol, name, text]) => (
                    <li key={name} className="flex gap-2">
                        <span className="font-black w-4 shrink-0 text-center" aria-hidden="true">{symbol}</span>
                        <span><b>{name}</b>: {text}</span>
                    </li>
                ))}
            </ul>
        </Section>

        <Section title="Card values and combos">
            <p>Number cards are worth their number, Aces 1, Jacks 10, Queens 15 and Kings 20.</p>
            <p>
                <b>Sets</b>: play 2 to 4 number cards of the same rank if they add up to 10 or less (two 5s, three
                3s, four 2s). <b>Animal companion</b>: an Ace can be paired with any one other card. Every suit in
                the combo uses its power.
            </p>
        </Section>

        <Section title="Hands and Jesters">
            <p>Hand limit: 8 cards solo, 7 for two players, 6 for three, 5 for four.</p>
            <p>A solo game always starts with at least one Diamond in your hand.</p>
            <p>
                <b>Three or four players</b>: the Tavern deck holds Jesters (one with three players, two with four).
                Playing one cancels the enemy’s immunity and lets you choose who goes next. <b>Solo</b>: you have two
                Jesters beside the table instead; use one at the start of a turn or before discarding to throw away
                your hand and draw back up to 8. Two players have no Jesters.
            </p>
        </Section>

        <Section title="Playing together">
            <p>
                Share the room link to fill seats; anyone who joins after the table is full watches. Use the
                chat to plan. The host starts new games, and seats
                are shuffled each deal.
            </p>
        </Section>

        <Section title="After the game">
            <p>
                The <b>play of the game</b> is the move that raised the table’s chance of winning the most over the next
                best option; the <b>worst move</b> gave up the most. A computer player judges them by playing on from
                each option hundreds of times, using only what that player could see. Jesters are left out: playing one
                (or a solo Jester, or picking who goes next after one) is never chosen, and never suggested as the better
                move. Press Watch to see the move in the replay.
            </p>
        </Section>
    </Modal>
);

export default Rules;
