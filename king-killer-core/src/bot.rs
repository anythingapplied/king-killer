//! A computer player, used to judge the moves of a finished game (`review`).
//!
//! It plays fair: it looks only at its own hand and at what the whole table
//! can see (the enemy, hand sizes, pile sizes, the discard pile). [`imagine`]
//! is how it thinks about the rest: it re-deals every hidden card at random,
//! so nothing it concludes can depend on where the cards really are. A test
//! holds it to that.
//!
//! [`Bot::choose`] scores each legal move by a few habits (what a card is
//! worth keeping, what a draw is worth, and so on). The strength of each habit
//! is a number in [`Habits`], tuned separately for each table size by an
//! evolution search: 80 rounds of 24 slightly different bots, each playing
//! 1,500 games, keeping the best. It wins about half of its games (70% with
//! three players), which a test keeps an eye on. Retune if the rules change.
//!
//! # Changes
//!
//! * 2026-12-23: Created, for the play of the game.

use crate::{Card, EnemyFate, GameRng, GameState, GameStatus, Rank, Suit, TurnPhase, hand_limit_for};

/// Enemies in the castle.
const ENEMIES: usize = 12;
/// Average value of a card drawn from the Tavern, for guessing at new cards.
const AVERAGE_CARD: f64 = 5.5;
/// No game comes near this many moves; it only guarantees a playout ends.
const MAX_PLAYOUT_MOVES: usize = 5_000;

/// One thing a player can do. Indices are positions in the hand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Move {
    Play(Vec<usize>),
    Yield,
    Discard(Vec<usize>),
    /// After a Jester: who goes next.
    NextPlayer(usize),
    /// A solo player's Jester, to refresh the hand.
    SoloJester,
}

impl Move {
    /// Makes the move. A refused move leaves `game` as it was.
    pub fn apply(&self, game: &mut GameState) -> Result<(), String> {
        match self {
            Move::Play(cards) => game.play_cards(cards.clone()),
            Move::Yield => game.yield_turn(),
            Move::Discard(cards) => game.discard_cards(cards.clone()),
            Move::NextPlayer(seat) => game.choose_next_player(*seat),
            Move::SoloJester => game.use_solo_jester(),
        }
    }

    /// The cards it uses from the current player's hand.
    pub fn cards(&self, game: &GameState) -> Vec<Card> {
        let hand = &game.players[game.current_player_index].hand;
        match self {
            Move::Play(cards) | Move::Discard(cards) => cards.iter().filter_map(|&i| hand.get(i).copied()).collect(),
            Move::Yield | Move::NextPlayer(_) | Move::SoloJester => Vec::new(),
        }
    }
}

/// How much the bot cares about each thing. Bigger is more; only the
/// comparison between them matters.
struct Habits {
    // What a card in hand is worth: a flat amount, more per ten points of
    // value, more again per ten points for its suit, and extras.
    card: f64,
    card_points: f64,
    hearts: f64,
    diamonds: f64,
    clubs: f64,
    spades: f64,
    royal: f64,
    ace: f64,
    jester: f64,
    // Playing a Jester: always, per ten enemy health, per ten attack, per card
    // held of the enemy's suit, and when the hand can't pay for the attack.
    jester_play: f64,
    jester_health: f64,
    jester_attack: f64,
    jester_suit: f64,
    jester_rescue: f64,
    // What a play achieves.
    draw: f64,
    heal: f64,
    /// Extra per healed card as the Tavern runs out.
    heal_when_low: f64,
    damage: f64,
    kill: f64,
    exact_kill: f64,
    shield: f64,
    // What a play risks.
    /// Killing an enemy while too weak to face the next one.
    next_enemy: f64,
    /// Not being able to pay for the attack.
    doom: f64,
    /// Added to every yield.
    yielding: f64,
    // Solo: how bad things must look before a Jester is spent.
    solo_jester_play: f64,
    solo_jester_discard: f64,
}

/// Tuned for 1, 2, 3 and 4 players, in that order (see the module notes).
const HABITS: [Habits; 4] = [
    Habits {
        card: 0.02, card_points: 1.18, hearts: 0.22, diamonds: 2.65, clubs: 0.16, spades: 0.38, royal: 0.73, ace: 1.24, jester: 0.0,
        jester_play: 0.0, jester_health: 0.0, jester_attack: 0.0, jester_suit: 0.0, jester_rescue: 0.0,
        draw: 1.11, heal: 0.26, heal_when_low: 0.26, damage: 3.05, kill: 0.20, exact_kill: 1.13, shield: 1.64,
        next_enemy: 1.18, doom: 54.87, yielding: 0.0, solo_jester_play: 31.74, solo_jester_discard: 24.0,
    },
    Habits {
        card: -0.33, card_points: 1.24, hearts: 0.19, diamonds: 3.71, clubs: 0.19, spades: 0.20, royal: 0.40, ace: 1.49, jester: 0.0,
        jester_play: 0.0, jester_health: 0.0, jester_attack: 0.0, jester_suit: 0.0, jester_rescue: 0.0,
        draw: 2.20, heal: 0.33, heal_when_low: 0.58, damage: 3.98, kill: 0.20, exact_kill: 1.34, shield: 2.81,
        next_enemy: 3.24, doom: 26.27, yielding: 0.25, solo_jester_play: 0.0, solo_jester_discard: 0.0,
    },
    Habits {
        card: -0.28, card_points: 0.66, hearts: 0.48, diamonds: 4.02, clubs: 0.25, spades: 0.34, royal: 0.52, ace: 0.86, jester: 0.36,
        jester_play: -0.01, jester_health: 0.23, jester_attack: 0.08, jester_suit: 0.27, jester_rescue: 3.87,
        draw: 1.64, heal: 0.23, heal_when_low: 0.68, damage: 2.65, kill: 0.34, exact_kill: 1.41, shield: 2.14,
        next_enemy: 9.05, doom: 18.27, yielding: -0.21, solo_jester_play: 0.0, solo_jester_discard: 0.0,
    },
    Habits {
        card: -0.36, card_points: 0.76, hearts: 0.82, diamonds: 3.65, clubs: 0.26, spades: 0.83, royal: 0.36, ace: 0.82, jester: 0.64,
        jester_play: 0.35, jester_health: 0.68, jester_attack: 0.27, jester_suit: 0.45, jester_rescue: 3.36,
        draw: 1.60, heal: 0.13, heal_when_low: 1.08, damage: 0.89, kill: 0.35, exact_kill: 1.64, shield: 2.28,
        next_enemy: 13.49, doom: 56.22, yielding: -0.66, solo_jester_play: 0.0, solo_jester_discard: 0.0,
    },
];

/// A legal move while it is being weighed: cards are bits of the hand, so
/// trying hundreds of them allocates nothing.
#[derive(Clone, Copy)]
enum Choice {
    Play(u32),
    Yield,
    Discard(u32),
    NextPlayer(usize),
    SoloJester,
}

impl Choice {
    fn to_move(self) -> Move {
        match self {
            Choice::Play(cards) => Move::Play(bits(cards).collect()),
            Choice::Yield => Move::Yield,
            Choice::Discard(cards) => Move::Discard(bits(cards).collect()),
            Choice::NextPlayer(seat) => Move::NextPlayer(seat),
            Choice::SoloJester => Move::SoloJester,
        }
    }
}

/// The positions of the set bits, lowest first.
fn bits(mut mask: u32) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        let next = (mask != 0).then(|| mask.trailing_zeros() as usize);
        mask &= mask.wrapping_sub(1);
        next
    })
}

/// Calls `visit` with every legal play from `hand` (`GameState::is_valid_combo`
/// is the rule; a test checks the two agree).
fn each_play(hand: &[Card], mut visit: impl FnMut(u32)) {
    let same_number = |a: &Card, b: &Card| matches!(a.rank, Rank::Number(_)) && a.rank == b.rank;
    for i in 0..hand.len() {
        visit(1 << i);
        for j in i + 1..hand.len() {
            let pair = 1 << i | 1 << j;
            let (a, b) = (&hand[i], &hand[j]);
            let companion = (a.rank == Rank::Ace || b.rank == Rank::Ace) && a.rank != Rank::Joker && b.rank != Rank::Joker;
            let value = a.attack_value();
            if companion || (same_number(a, b) && value * 2 <= 10) {
                visit(pair);
            }
            if !same_number(a, b) || value * 3 > 10 {
                continue;
            }
            for k in j + 1..hand.len() {
                if !same_number(a, &hand[k]) {
                    continue;
                }
                visit(pair | 1 << k);
                if value * 4 <= 10 {
                    (k + 1..hand.len()).filter(|&l| same_number(a, &hand[l])).for_each(|l| visit(pair | 1 << k | 1 << l));
                }
            }
        }
    }
}

/// What the current player weighs a move with: the hand, and the table as
/// everyone sees it.
struct View<'a> {
    game: &'a GameState,
    habits: &'a Habits,
    hand: &'a [Card],
    /// Each card's value, and what it is worth keeping, by position.
    values: [i32; MAX_HAND],
    worth: [f64; MAX_HAND],
    health: i32,
    /// The enemy's attack after shields.
    attack: i32,
}

/// The largest hand limit (a solo player's).
const MAX_HAND: usize = 8;

impl<'a> View<'a> {
    fn new(game: &'a GameState, habits: &'a Habits) -> Self {
        let hand = &game.players[game.current_player_index].hand;
        let (mut values, mut worth) = ([0; MAX_HAND], [0.0; MAX_HAND]);
        for (i, card) in hand.iter().enumerate() {
            values[i] = card.attack_value() as i32;
            worth[i] = card_worth(card, habits);
        }
        let (health, base_attack) = game.active_enemy.as_ref().map_or((0, 0), |e| (e.current_health, e.base_attack));
        View { game, habits, hand, values, worth, health, attack: (base_attack - game.shield_value).max(0) }
    }

    fn value_of(&self, cards: u32) -> i32 {
        bits(cards).map(|i| self.values[i]).sum()
    }

    fn worth_of(&self, cards: u32) -> f64 {
        bits(cards).map(|i| self.worth[i]).sum()
    }

    /// The whole hand.
    fn all(&self) -> u32 {
        (1 << self.hand.len()) - 1
    }

    /// The least the bot can give up from `cards` to cover `damage`; `None`
    /// if they can't cover it.
    fn cheapest_discard(&self, cards: u32, damage: i32) -> Option<f64> {
        if damage <= 0 {
            return Some(0.0);
        }
        let mut best: Option<f64> = None;
        let mut subset = cards;
        while subset != 0 {
            if self.value_of(subset) >= damage {
                let cost = self.worth_of(subset);
                best = Some(best.map_or(cost, |b| b.min(cost)));
            }
            subset = (subset - 1) & cards;
        }
        best
    }

    /// Cards drawn by a Diamonds play of `value` once `left` cards remain in
    /// hand: (by this player, by the whole table).
    fn draws(&self, value: i32, left: usize, healed: usize) -> (usize, usize) {
        let players = self.game.players.len();
        let limit = hand_limit_for(players as u32);
        let me = self.game.current_player_index;
        let mut room = [0usize; 4];
        for (offset, space) in room.iter_mut().enumerate().take(players) {
            let held = if offset == 0 { left } else { self.game.players[(me + offset) % players].hand.len() };
            *space = limit.saturating_sub(held);
        }
        let drawable = (value as usize).min(self.game.tavern_deck.len() + healed);
        let (mut mine, mut drawn, mut seat) = (0, 0, 0);
        while drawn < drawable && room.iter().any(|&space| space > 0) {
            if room[seat] > 0 {
                room[seat] -= 1;
                drawn += 1;
                mine += usize::from(seat == 0);
            }
            seat = (seat + 1) % players;
        }
        (mine, drawn)
    }

    /// Scores playing a Jester.
    fn score_jester(&self, cards: u32) -> f64 {
        let h = self.habits;
        let Some(enemy) = &self.game.active_enemy else { return 0.0 };
        let suited = self.hand.iter().filter(|c| c.suit == enemy.card.suit).count() as f64;
        let mut score = h.jester_play - self.worth_of(cards)
            + h.jester_health * f64::from(self.health) / 10.0
            + h.jester_attack * f64::from(self.attack) / 10.0
            + h.jester_suit * suited;
        // A Jester skips the enemy's attack: the way out of one that is too
        // big. The margin leaves a little for the card a normal play would use.
        if self.value_of(self.all()) < self.attack + 4 {
            score += h.jester_rescue;
        }
        if enemy.is_jester_active {
            score -= 50.0; // nothing left to cancel; only as a last resort
        }
        score
    }

    /// Scores a play of `cards`, or a yield when there are none.
    fn score_play(&self, cards: u32) -> f64 {
        if bits(cards).any(|i| self.hand[i].rank == Rank::Joker) {
            return self.score_jester(cards);
        }
        let h = self.habits;
        let powered = |suit: Suit| bits(cards).any(|i| self.hand[i].suit == Some(suit)) && !self.game.is_enemy_immune(suit);
        let value = self.value_of(cards);
        let rest = self.all() & !cards;

        let healed = if powered(Suit::Hearts) { (value as usize).min(self.game.discard_pile.len()) } else { 0 };
        let (mine, drawn) = if powered(Suit::Diamonds) { self.draws(value, rest.count_ones() as usize, healed) } else { (0, 0) };
        let damage = if powered(Suit::Clubs) { value * 2 } else { value };
        let tavern_low = 1.0 - (self.game.tavern_deck.len() as f64 / 25.0).min(1.0);

        let mut score = h.draw * drawn as f64 + healed as f64 * (h.heal + h.heal_when_low * tavern_low)
            + h.damage * f64::from(damage.min(self.health)) / 10.0
            - self.worth_of(cards);
        if cards == 0 {
            score += h.yielding;
        }

        // Guess at the cards about to be drawn.
        let coming = mine as f64 * AVERAGE_CARD;
        if damage >= self.health {
            // Killed: the same player faces the next enemy straight away.
            let next_attack = self.game.castle_deck.last().map_or(0, Card::attack_value);
            let held = f64::from(self.value_of(rest)) + coming;
            score += h.kill - h.next_enemy * (f64::from(next_attack) * 1.2 - held).max(0.0) / 10.0;
            if damage == self.health {
                score += h.exact_kill;
            }
            return score;
        }

        let blocked = if powered(Suit::Spades) { value.min(self.attack) } else { 0 };
        let attack = self.attack - blocked;
        let turns_left = (f64::from(self.health - damage) / 10.0).min(4.0);
        score += h.shield * f64::from(blocked) / 10.0 * turns_left;
        match self.cheapest_discard(rest, attack) {
            Some(cost) => score - cost,
            None => {
                // Only the cards about to be drawn can save this player.
                let short = f64::from(attack - self.value_of(rest));
                let survive = if mine == 0 {
                    0.0
                } else {
                    let spread = 2.8 * (mine as f64).sqrt();
                    1.0 / (1.0 + (-1.7 * (coming - short) / spread).exp())
                };
                score - self.worth_of(rest) - (1.0 - survive) * h.doom
            }
        }
    }

    /// Calls `visit` with every legal move and its score.
    fn each_move(&self, mut visit: impl FnMut(f64, Choice)) {
        let game = self.game;
        let players = game.players.len();
        match game.phase {
            TurnPhase::AwaitingNextPlayer => {
                // Whoever holds the most cards; a tie goes to the nearest seat,
                // starting with the Jester's own player.
                for offset in 0..players {
                    let seat = (game.current_player_index + offset) % players;
                    visit(game.players[seat].hand.len() as f64 - offset as f64 / 10.0, Choice::NextPlayer(seat));
                }
            }
            TurnPhase::AwaitingDiscard { damage_to_take } => {
                for cards in 1..=self.all() {
                    if self.value_of(cards) >= damage_to_take {
                        visit(-self.worth_of(cards), Choice::Discard(cards));
                    }
                }
                if game.solo_jesters > 0 {
                    visit(-self.habits.solo_jester_discard, Choice::SoloJester);
                }
            }
            TurnPhase::AwaitingPlay => {
                each_play(self.hand, |cards| visit(self.score_play(cards), Choice::Play(cards)));
                if players > 1 && game.consecutive_yields + 1 < players {
                    visit(self.score_play(0), Choice::Yield);
                }
                if game.solo_jesters > 0 {
                    visit(-self.habits.solo_jester_play, Choice::SoloJester);
                }
            }
        }
    }
}

/// What a card is worth keeping.
fn card_worth(card: &Card, h: &Habits) -> f64 {
    let Some(suit) = card.suit else { return h.jester };
    let suit_worth = match suit {
        Suit::Hearts => h.hearts,
        Suit::Diamonds => h.diamonds,
        Suit::Clubs => h.clubs,
        Suit::Spades => h.spades,
    };
    let extra = match card.rank {
        Rank::Ace => h.ace,
        Rank::Jack | Rank::Queen | Rank::King => h.royal,
        Rank::Number(_) | Rank::Joker => 0.0,
    };
    h.card + (h.card_points + suit_worth) * f64::from(card.attack_value()) / 10.0 + extra
}

/// The computer player for one table size.
pub struct Bot {
    habits: &'static Habits,
}

impl Bot {
    /// # Panics
    /// Panics unless `players` is 1-4, the table sizes the game has.
    pub fn for_players(players: usize) -> Self {
        assert!((1..=HABITS.len()).contains(&players), "no bot for {players} players");
        Bot { habits: &HABITS[players - 1] }
    }

    /// The move it would make, or `None` once the game is over.
    pub fn choose(&self, game: &GameState) -> Option<Move> {
        if game.status != GameStatus::InProgress {
            return None;
        }
        let mut best: Option<(f64, Choice)> = None;
        View::new(game, self.habits).each_move(|score, option| {
            if best.is_none_or(|(top, _)| score > top) {
                best = Some((score, option));
            }
        });
        best.map(|(_, option)| option.to_move())
    }

    /// The moves it likes best, up to `count`, best first.
    pub fn shortlist(&self, game: &GameState, count: usize) -> Vec<Move> {
        if game.status != GameStatus::InProgress {
            return Vec::new();
        }
        let mut scored = Vec::new();
        View::new(game, self.habits).each_move(|score, option| scored.push((score, option)));
        scored.sort_by(|a, b| b.0.total_cmp(&a.0));
        scored.into_iter().take(count).map(|(_, option)| option.to_move()).collect()
    }

    /// Plays `game` to its end, every seat played by this bot. Returns
    /// whether the table won.
    pub fn play_out(&self, game: &mut GameState) -> bool {
        for _ in 0..MAX_PLAYOUT_MOVES {
            let Some(next) = self.choose(game) else { break };
            if next.apply(game).is_err() {
                debug_assert!(false, "the bot chose a refused move: {next:?}");
                break;
            }
        }
        game.status == GameStatus::Won
    }
}

/// Enemies beaten so far.
fn enemies_beaten(game: &GameState) -> usize {
    ENEMIES - game.castle_deck.len() - usize::from(game.active_enemy.is_some())
}

/// The hidden cards everyone can place all the same: an enemy killed exactly
/// goes on top of the Tavern in full view, and whoever draws next has it,
/// until it is played or discarded.
#[derive(Debug, Clone, Default)]
pub struct KnownCards(Vec<u32>);

impl KnownCards {
    /// Makes `next` on `game`, keeping track of what the table saw.
    pub fn apply(&mut self, game: &mut GameState, next: &Move) -> Result<(), String> {
        let beaten = enemies_beaten(game);
        next.apply(game)?;
        if enemies_beaten(game) > beaten && game.last_enemy_fate == Some(EnemyFate::Tavern) {
            self.0.extend(game.tavern_deck.last().map(|card| card.id));
        }
        self.0.retain(|id| !game.discard_pile.iter().chain(&game.played_cards).any(|card| card.id == *id));
        Ok(())
    }

    fn contains(&self, card: &Card) -> bool {
        self.0.contains(&card.id)
    }
}

/// A game that fits everything the current player can see, with the rest
/// drawn at random from `seed`: the other hands, the order of the Tavern,
/// the enemies still to come and future shuffles.
///
/// Hidden cards are sorted before they are shuffled, so the result depends
/// only on *which* cards are hidden, never on where they really are.
pub fn imagine(game: &GameState, known: &KnownCards, seed: u64) -> GameState {
    let mut rng = GameRng::new(seed);
    let mut dream = game.clone();
    dream.game_log.clear();
    let me = game.current_player_index;

    let others = dream.players.iter_mut().enumerate().filter(|(seat, _)| *seat != me).flat_map(|(_, player)| player.hand.iter_mut());
    let mut hidden: Vec<&mut Card> = dream.tavern_deck.iter_mut().chain(others).filter(|card| !known.contains(card)).collect();
    let mut cards: Vec<Card> = hidden.iter().map(|card| **card).collect();
    cards.sort_unstable_by_key(|card| card.id);
    rng.shuffle(&mut cards);
    for (place, card) in hidden.iter_mut().zip(cards) {
        **place = card;
    }

    // Jacks come first, then Queens, then Kings; only the order within each
    // rank is hidden.
    for rank in dream.castle_deck.chunk_by_mut(|a, b| a.rank == b.rank) {
        rank.sort_unstable_by_key(|card| card.id);
        rng.shuffle(rank);
    }
    dream.rng = GameRng::new(rng.next_u64());
    dream
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// Games to play per table size: enough to see what the test looks for.
    const GAMES: u64 = 60;

    /// Plays whole games with the bot, calling `look` before every move.
    fn watch(mut look: impl FnMut(&GameState, &KnownCards)) {
        for players in 1..=4 {
            let bot = Bot::for_players(players as usize);
            for seed in 0..GAMES {
                let mut game = GameState::new_with_seed(seed, players);
                let mut known = KnownCards::default();
                while let Some(next) = bot.choose(&game) {
                    look(&game, &known);
                    known.apply(&mut game, &next).unwrap();
                }
                assert_ne!(game.status, GameStatus::InProgress, "{players}p seed {seed} never ended");
            }
        }
    }

    #[test]
    fn each_play_finds_exactly_the_legal_combos() {
        let mut hands = 0;
        watch(|game, _| {
            let hand = &game.players[game.current_player_index].hand;
            let mut found = Vec::new();
            each_play(hand, |cards| found.push(cards));
            let unique: BTreeSet<u32> = found.iter().copied().collect();
            assert_eq!(unique.len(), found.len(), "a play was listed twice");
            let legal: BTreeSet<u32> = (1..1u32 << hand.len())
                .filter(|&cards| GameState::is_valid_combo(&bits(cards).map(|i| hand[i]).collect::<Vec<_>>()))
                .collect();
            assert_eq!(unique, legal, "{hand:?}");
            hands += 1;
        });
        assert!(hands > 1_000);
        // Four 2s are rare in play, so check the largest set by hand.
        let twos: Vec<Card> = Suit::all().iter().zip(1..).map(|(&suit, id)| Card::new(suit, Rank::Number(2), id)).collect();
        let mut plays = 0;
        each_play(&twos, |_| plays += 1);
        assert_eq!(plays, 15, "every selection of four 2s is legal");
    }

    #[test]
    fn an_imagined_game_changes_only_what_is_hidden() {
        let mut moved = 0;
        let mut placed = 0;
        watch(|game, known| {
            let dream = imagine(game, known, 7);
            let me = game.current_player_index;
            assert_eq!(dream.players[me].hand, game.players[me].hand);
            assert_eq!(dream.discard_pile, game.discard_pile);
            assert_eq!(dream.active_enemy, game.active_enemy);
            assert_eq!(dream.tavern_deck.len(), game.tavern_deck.len());
            let ids = |g: &GameState| -> BTreeSet<u32> {
                g.players.iter().flat_map(|p| &p.hand).chain(&g.tavern_deck).chain(&g.castle_deck).map(|c| c.id).collect()
            };
            assert_eq!(ids(&dream), ids(game), "no card appears or disappears");
            for (mine, theirs) in dream.castle_deck.iter().zip(&game.castle_deck) {
                assert_eq!(mine.rank, theirs.rank, "Jacks, then Queens, then Kings");
            }
            for (i, card) in game.tavern_deck.iter().enumerate().filter(|(_, card)| known.contains(card)) {
                assert_eq!(dream.tavern_deck[i], *card, "a card the table can place stays put");
                placed += 1;
            }
            moved += usize::from(dream.tavern_deck != game.tavern_deck);
        });
        assert!(moved > 1_000 && placed > 50, "moved {moved}, placed {placed}");
    }

    #[test]
    fn the_bot_never_uses_hidden_cards() {
        // The same table with the hidden cards somewhere else must look the
        // same to it, both when it chooses and when it imagines.
        watch(|game, known| {
            let bot = Bot::for_players(game.players.len());
            let elsewhere = imagine(game, known, 99);
            assert_eq!(bot.choose(game), bot.choose(&elsewhere));
            let (a, b) = (imagine(game, known, 5), imagine(&elsewhere, known, 5));
            assert_eq!(a.tavern_deck, b.tavern_deck);
            assert_eq!(a.castle_deck, b.castle_deck);
            assert_eq!(a.rng, b.rng);
        });
    }

    #[test]
    fn the_bot_is_a_strong_player() {
        // Measured over 40,000 games: 51%, 54%, 69% and 53%. The floor leaves
        // room for chance over this many, so failing it means the rules or
        // the bot changed: retune it.
        const SAMPLE: u64 = 2_000;
        for (players, floor) in [(1, 0.45), (2, 0.48), (3, 0.63), (4, 0.47)] {
            let bot = Bot::for_players(players as usize);
            let wins = (0..SAMPLE).filter(|seed| bot.play_out(&mut GameState::new_with_seed(1_000_000 + seed, players))).count();
            let rate = wins as f64 / SAMPLE as f64;
            assert!(rate > floor, "{players} players: won {rate:.2}, expected more than {floor}");
        }
    }

    #[test]
    fn a_shortlist_starts_with_the_chosen_move() {
        watch(|game, _| {
            let bot = Bot::for_players(game.players.len());
            let list = bot.shortlist(game, 3);
            assert!(list.len() <= 3);
            assert_eq!(list.first(), bot.choose(game).as_ref());
            for option in list {
                option.apply(&mut game.clone()).unwrap_or_else(|e| panic!("{option:?} was refused: {e}"));
            }
        });
    }
}
