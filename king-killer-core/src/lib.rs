//! King Killer rules engine.
//!
//! Pure game logic with no I/O: the server owns transport and persistence, this
//! crate owns what is legal and what it does. Every state transition goes
//! through a `&mut GameState` method returning `Result<(), String>`; a rejected
//! action leaves the state exactly as it was.
//!
//! Determinism is the load-bearing property. A game is fully reproducible from
//! `(seed, RULES_VERSION, ordered actions)`, which is what the server's history
//! table stores. Two things follow from that:
//!
//! * All randomness goes through [`GameRng`]. Never reach for a thread RNG.
//! * Any change to rules *or* to the RNG must bump [`RULES_VERSION`], or stored
//!   histories will silently replay into a different game.
//! * A change to how play goes *after* the deal must also raise
//!   [`PLAY_RULES_SINCE`] to the new version. Replays accept every version
//!   from `PLAY_RULES_SINCE` up, so leaving it behind would replay older games
//!   under the new rules of play.
//!
//! Some rules here are mirrored in `frontend/src/gameLogic.ts` so the UI can
//! grey out illegal plays. The server is authoritative and rejects bad actions
//! silently, so a divergence surfaces as a click that does nothing — keep
//! `is_valid_combo`, `Card::attack_value` and `calculate_attack_value` in step
//! with their TypeScript counterparts.
//!
//! # Changes
//!
//! * 2026-12-02: `GameRng::pick` and `GameRng::shuffle` made public so the
//!   server can shuffle seats and draw the starter from a deal's seed. The
//!   algorithm and every existing stream are unchanged.
//! * 2026-12-08: Rules version 5: a solo hand always opens with at least one
//!   Diamond (the Tavern deck is reshuffled until it does). `new_with_seed_under`
//!   deals as an older version did, for a deal promised before the change
//!   (the daily challenge); `PLAY_RULES_SINCE` marks the versions whose play
//!   after the deal is unchanged, which replays rely on.
//! * 2026-12-14: The docs on bumping versions now cover `PLAY_RULES_SINCE`
//!   too (review of #38).
//! * 2026-12-23: Added `bot` (a fair computer player) and `review` (the best
//!   and worst move of a finished game). The rules are unchanged.

pub mod bot;
pub mod lab;
pub mod review;

use serde::{Deserialize, Serialize};

/// Bump whenever game rules OR the deterministic RNG algorithm change. If
/// the change touches play after the deal (not only the deal itself), raise
/// [`PLAY_RULES_SINCE`] to the new value as well.
pub const RULES_VERSION: u32 = 5;

/// The oldest rules version whose play after the deal is the same as today's.
/// A game started from a stored deal under any version from here up to
/// [`RULES_VERSION`] plays out identically (version 5 changed only the deal).
/// Replays accept exactly this range, so any change to play after the deal
/// must raise this to the new [`RULES_VERSION`].
pub const PLAY_RULES_SINCE: u32 = 4;

/// The oldest version [`GameState::new_with_seed_under`] can deal as.
pub const OLDEST_DEALABLE_VERSION: u32 = 4;

/// From this version on, a solo hand always opens with a Diamond.
const SOLO_DIAMOND_SINCE: u32 = 5;

/// Reshuffles allowed while looking for a solo hand with a Diamond. About one
/// shuffle in thirteen misses, so this limit is never reached in practice; it
/// only guarantees the loop ends.
const MAX_DIAMOND_RESHUFFLES: usize = 1000;

/// Deterministic, portable PRNG for all game randomness (SplitMix64).
///
/// Pure 64-bit wrapping integer math, so output is identical on every
/// platform/toolchain for the same seed — required for replaying `game_history`
/// from a stored seed. It is intentionally NOT a CSPRNG (irrelevant for a card
/// game). Changing this algorithm MUST bump [`RULES_VERSION`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameRng {
    state: u64,
}

impl Default for GameRng {
    fn default() -> Self {
        Self::new(0)
    }
}

impl GameRng {
    pub fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Uniform index in `0..=max`. Mod-bias is negligible for the deck sizes
    /// used here (< 2^-40) and determinism is what matters.
    fn next_index(&mut self, max: usize) -> usize {
        (self.next_u64() % (max as u64 + 1)) as usize
    }

    /// Uniform index in `0..len`, for callers outside the rules (the server's
    /// seating). `None` for an empty range. Same draw as the deck shuffles, so
    /// adding it changed no stream and needed no `RULES_VERSION` bump.
    pub fn pick(&mut self, len: usize) -> Option<usize> {
        len.checked_sub(1).map(|max| self.next_index(max))
    }

    /// Fisher-Yates shuffle - the one the decks use, for callers outside the
    /// rules.
    pub fn shuffle<T>(&mut self, slice: &mut [T]) {
        shuffle(slice, self);
    }
}

/// Resolution priority for suit powers.
///
/// Hearts must resolve before Diamonds (heal into the Tavern deck, *then* draw
/// from it). Clubs and Spades are order-independent, but they still need a
/// fixed rank: a comparator that reports most pairs as `Equal` while reporting
/// one pair as ordered is not a total order, which silently produces the wrong
/// order and can panic on newer toolchains.
fn suit_resolution_order(suit: Suit) -> u8 {
    match suit {
        Suit::Hearts => 0,
        Suit::Diamonds => 1,
        Suit::Clubs => 2,
        Suit::Spades => 3,
    }
}

/// Validates hand indices coming off the wire and returns them sorted
/// descending, which is the order they must be removed in so earlier removals
/// don't shift later ones.
///
/// Duplicates are rejected: because each `remove` shifts the hand, a repeated
/// index used to pull out a *different* card, letting a client play or discard
/// cards it never selected.
fn validate_hand_indices(indices: &[usize], hand_len: usize) -> Result<Vec<usize>, String> {
    if indices.is_empty() {
        return Err("No cards selected".to_string());
    }
    let mut sorted = indices.to_vec();
    sorted.sort_unstable_by(|a, b| b.cmp(a));
    if sorted[0] >= hand_len {
        return Err("Invalid card index".to_string());
    }
    if sorted.windows(2).any(|w| w[0] == w[1]) {
        return Err("Duplicate card index".to_string());
    }
    Ok(sorted)
}

/// Hand limit by table size (8/7/6/5 for 1-4 players).
///
/// Both the deal and [`GameState::hand_limit`] go through this, so the two
/// can't drift apart - they previously each carried their own copy of the
/// table, and a field named `max_hand_size` sitting next to a method of the
/// same name made the duplication easy to miss.
fn hand_limit_for(player_count: u32) -> usize {
    match player_count {
        1 => 8,
        2 => 7,
        3 => 6,
        _ => 5,
    }
}

/// Removes `sorted_desc` (validated, highest index first) from a hand and
/// returns the cards in that order.
fn take_cards(hand: &mut Vec<Card>, sorted_desc: &[usize]) -> Vec<Card> {
    sorted_desc.iter().map(|&idx| hand.remove(idx)).collect()
}

/// Puts cards taken by [`take_cards`] back exactly where they came from.
///
/// Appending them instead would silently reorder the hand every time a play or
/// discard was rejected.
fn restore_cards(hand: &mut Vec<Card>, sorted_desc: &[usize], cards: Vec<Card>) {
    for (&idx, card) in sorted_desc.iter().rev().zip(cards.into_iter().rev()) {
        hand.insert(idx, card);
    }
}

/// Fisher-Yates shuffle using [`GameRng`].
fn shuffle<T>(slice: &mut [T], rng: &mut GameRng) {
    for i in (1..slice.len()).rev() {
        let j = rng.next_index(i);
        slice.swap(i, j);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Suit {
    Hearts,
    Diamonds,
    Clubs,
    Spades,
}

impl Suit {
    pub fn all() -> [Suit; 4] {
        [Suit::Hearts, Suit::Diamonds, Suit::Clubs, Suit::Spades]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Rank {
    Number(u8),
    Ace, // Animal Companion
    Jack,
    Queen,
    King,
    Joker,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Card {
    pub suit: Option<Suit>,
    pub rank: Rank,
    pub id: u32,
}

impl Card {
    pub fn new(suit: Suit, rank: Rank, id: u32) -> Self {
        Self {
            suit: Some(suit),
            rank,
            id,
        }
    }

    pub fn joker(id: u32) -> Self {
        Self {
            suit: None,
            rank: Rank::Joker,
            id,
        }
    }

    pub fn attack_value(&self) -> u32 {
        match self.rank {
            Rank::Number(n) => n as u32,
            Rank::Ace => 1,
            Rank::Jack => 10,
            Rank::Queen => 15,
            Rank::King => 20,
            Rank::Joker => 0,
        }
    }

}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Enemy {
    pub card: Card,
    pub current_health: i32,
    pub max_health: i32,
    pub base_attack: i32,
    pub is_jester_active: bool, // Jester negates immunity
}

impl Enemy {
    /// # Panics
    /// Panics if `card` is not a Jack, Queen or King. Enemies only ever come
    /// from the castle deck, which holds face cards exclusively.
    pub fn new(card: Card) -> Self {
        let health = match card.rank {
            Rank::Jack => 20,
            Rank::Queen => 30,
            Rank::King => 40,
            _ => panic!("Invalid enemy rank: enemies must be face cards"),
        };
        /* An enemy's attack is just the card's own value, so don't keep a
           second copy of that table here. */
        let attack = card.attack_value() as i32;

        Self {
            card,
            current_health: health,
            max_health: health,
            base_attack: attack,
            is_jester_active: false,
        }
    }

    pub fn is_immune(&self, suit: Suit) -> bool {
        if self.is_jester_active {
            return false;
        }
        self.card.suit == Some(suit)
    }
}

/// What happened in a single game-log entry. Unit variants, so they serialize
/// as plain strings and the client can switch on them directly.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum LogKind {
    Played,
    Yielded,
    Discarded,
    /// A solo player burned a Jester to refresh their hand.
    Jester,
    EnemyDefeated,
    EnemyRevealed,
    /// A player took their last move back. Logged on the restored state, so
    /// the table sees that it happened even though the move itself is gone.
    Undone,
}

/// One event in the running game log.
///
/// `player` is `None` for table events that belong to nobody (an enemy being
/// revealed or defeated). `cards` is empty for a yield.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogEntry {
    pub player: Option<usize>,
    pub kind: LogKind,
    pub cards: Vec<Card>,
}

/// The whole state is broadcast on every action, so the log is capped to keep
/// that payload bounded. Oldest entries fall off the front.
const GAME_LOG_CAP: usize = 200;

/// One turn's contribution to the current enemy: who acted, and what they put
/// on the table. An empty `cards` is a yield.
///
/// `played_cards` flattens every card into one pile, which loses the grouping —
/// you can't tell a played pair of 5s from two separate 5s. This keeps the
/// shape of each play so the board can show the fight turn by turn.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlayRecord {
    pub player: usize,
    pub cards: Vec<Card>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Player {
    pub id: u32,
    pub name: String,
    pub hand: Vec<Card>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum TurnPhase {
    AwaitingPlay,
    AwaitingDiscard { damage_to_take: i32 },
    /// A Jester was just played in a 3+ player game. Step 3 and 4 are skipped
    /// and the player who played the Jester picks who takes the next turn.
    AwaitingNextPlayer,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum GameStatus {
    InProgress,
    Won,
    Lost(String), // Reason for loss
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum EnemyFate {
    /// Damage exactly equal to the enemy's health: card goes to the Tavern deck.
    Tavern,
    /// Overkill: card goes to the Discard pile.
    Discard,
}

fn current_rules_version() -> u32 {
    RULES_VERSION
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GameState {
    /// Rules version that produced this state. Replay/migration gate on it.
    #[serde(default = "current_rules_version")]
    pub version: u32,
    /// Original seed for this deal. `GameRng::new(seed)` reproduces the deal.
    #[serde(default)]
    pub seed: u64,
    /// Live deterministic RNG state (advances with every random draw/shuffle).
    /// `#[serde(default)]` lets legacy snapshots (pre-seed) still load.
    #[serde(default)]
    pub rng: GameRng,
    pub players: Vec<Player>,
    pub current_player_index: usize,
    pub tavern_deck: Vec<Card>,
    pub castle_deck: Vec<Card>,
    pub discard_pile: Vec<Card>,
    pub played_cards: Vec<Card>, // Cards played against current enemy
    /// Every play against the current enemy, in order and still grouped as it
    /// was played. Reset whenever the enemy changes. `#[serde(default)]` keeps
    /// older snapshots loadable.
    #[serde(default)]
    pub play_log: Vec<PlayRecord>,
    /// Running history of the whole game, oldest first. Unlike `play_log` this
    /// survives across enemies. Capped at [`GAME_LOG_CAP`].
    #[serde(default)]
    pub game_log: Vec<LogEntry>,
    /// The most recent play. `Some(vec![])` means the player yielded — an empty
    /// play is still a play, and the UI shows it as "Yield" rather than leaving
    /// the previous player's cards on screen as if nothing happened.
    pub last_played: Option<Vec<Card>>,
    pub last_discarded: Option<Vec<Card>>,
    pub active_enemy: Option<Enemy>,
    pub status: GameStatus,
    pub shield_value: i32, // Spades accumulated against current enemy
    pub phase: TurnPhase,
    pub solo_jesters: u32,
    pub max_hand_size: usize,
    /// How the most recently defeated enemy card was resolved, used for
    /// client-side defeat animations. `None` until an enemy has been defeated.
    pub last_enemy_fate: Option<EnemyFate>,
    /// Yields taken in a row since the last card was played. A player may not
    /// yield when every other player yielded on their most recent turn, which
    /// would otherwise stall the table forever. `#[serde(default)]` lets
    /// pre-existing snapshots load.
    #[serde(default)]
    pub consecutive_yields: usize,
}

impl GameState {
    /// Create a game deal with a fresh (random) seed.
    pub fn new(num_players: u32) -> Self {
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::time::{SystemTime, UNIX_EPOCH};

        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        // Mix wall-clock time with a per-process counter so seeds don't collide
        // even if games are created in the same nanosecond.
        let seed = nanos ^ counter.rotate_left(32) ^ counter.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        Self::new_with_seed(seed, num_players)
    }

    /// Create a game deal from an explicit seed. Identical deals for identical
    /// seeds — the basis for replaying `game_history` from a stored seed.
    /// # Panics
    /// Panics unless `num_players` is 1-4. Callers taking a player count from
    /// untrusted input must validate or clamp it first.
    pub fn new_with_seed(seed: u64, num_players: u32) -> Self {
        Self::new_with_seed_under(seed, num_players, RULES_VERSION)
    }

    /// Deals `seed` exactly as `rules_version` did, so a deal promised under
    /// older rules (today's daily challenge) stays the same after a change.
    /// # Panics
    /// Panics unless `num_players` is 1-4 and `rules_version` is between
    /// [`OLDEST_DEALABLE_VERSION`] and [`RULES_VERSION`].
    pub fn new_with_seed_under(seed: u64, num_players: u32, rules_version: u32) -> Self {
        assert!(
            (OLDEST_DEALABLE_VERSION..=RULES_VERSION).contains(&rules_version),
            "cannot deal as rules version {rules_version}"
        );
        let mut rng = GameRng::new(seed);
        let mut next_id = 1;

        // Create Castle Deck
        let mut kings: Vec<Card> = Suit::all()
            .iter()
            .map(|&s| {
                let c = Card::new(s, Rank::King, next_id);
                next_id += 1;
                c
            })
            .collect();
        shuffle(&mut kings, &mut rng);

        let mut queens: Vec<Card> = Suit::all()
            .iter()
            .map(|&s| {
                let c = Card::new(s, Rank::Queen, next_id);
                next_id += 1;
                c
            })
            .collect();
        shuffle(&mut queens, &mut rng);

        let mut jacks: Vec<Card> = Suit::all()
            .iter()
            .map(|&s| {
                let c = Card::new(s, Rank::Jack, next_id);
                next_id += 1;
                c
            })
            .collect();
        shuffle(&mut jacks, &mut rng);

        let mut castle_deck = Vec::new();
        castle_deck.extend(kings);
        castle_deck.extend(queens);
        castle_deck.extend(jacks);

        // Create Tavern Deck
        let mut tavern_deck = Vec::new();
        for &suit in &Suit::all() {
            for n in 2..=10 {
                 tavern_deck.push(Card::new(suit, Rank::Number(n), next_id));
                 next_id += 1;
            }
            tavern_deck.push(Card::new(suit, Rank::Ace, next_id));
            next_id += 1;
        }

        let (jesters, solo_jesters) = match num_players {
            1 => (0, 2),
            2 => (0, 0),
            3 => (1, 0),
            4 => (2, 0),
            _ => panic!("Invalid number of players: King Killer is a 1-4 player game"),
        };
        let max_hand_size = hand_limit_for(num_players);

        for _ in 0..jesters {
            tavern_deck.push(Card::joker(next_id));
            next_id += 1;
        }
        shuffle(&mut tavern_deck, &mut rng);

        // Solo: Diamonds are the only way to draw, so the opening hand (the
        // last cards of the deck, dealt by pop) must hold one. Reshuffled
        // from the same RNG, so the deal stays reproducible from its seed.
        if num_players == 1 && rules_version >= SOLO_DIAMOND_SINCE {
            let has_diamond = |deck: &[Card]| {
                deck.iter().rev().take(max_hand_size).any(|card| card.suit == Some(Suit::Diamonds))
            };
            for _ in 0..MAX_DIAMOND_RESHUFFLES {
                if has_diamond(&tavern_deck) {
                    break;
                }
                shuffle(&mut tavern_deck, &mut rng);
            }
        }

        // Create Players
        let mut players = Vec::new();
        for i in 0..num_players {
            let mut hand = Vec::new();
            for _ in 0..max_hand_size {
                if let Some(card) = tavern_deck.pop() {
                    hand.push(card);
                }
            }
            players.push(Player { id: i, name: String::new(), hand });
        }

        let mut state = GameState {
            version: rules_version,
            seed,
            rng,
            players,
            current_player_index: 0,
            tavern_deck,
            castle_deck,
            discard_pile: Vec::new(),
            played_cards: Vec::new(),
            play_log: Vec::new(),
            game_log: Vec::new(),
            last_played: None,
            last_discarded: None,
            active_enemy: None,
            status: GameStatus::InProgress,
            shield_value: 0,
            phase: TurnPhase::AwaitingPlay,
            solo_jesters,
            max_hand_size,
            last_enemy_fate: None,
            consecutive_yields: 0,
        };

        state.next_enemy();

        // A random player takes the first turn. Drawn from the same
        // deterministic RNG so seed-based replay stays byte-identical.
        // Consuming this draw changes the RNG stream vs RULES_VERSION 2,
        // which is why the version was bumped.
        let player_count = state.players.len();
        if player_count > 1 {
            state.current_player_index = rng.next_index(player_count - 1) as usize;
        }

        state
    }

    pub fn next_enemy(&mut self) {
        if let Some(card) = self.castle_deck.pop() {
            self.log(None, LogKind::EnemyRevealed, vec![card.clone()]);
            self.active_enemy = Some(Enemy::new(card));
            self.shield_value = 0;
            self.played_cards = Vec::new();
            self.play_log = Vec::new();
            self.phase = TurnPhase::AwaitingPlay;
        } else {
            self.status = GameStatus::Won;
        }
    }

    pub fn use_solo_jester(&mut self) -> Result<(), String> {
        if self.players.len() != 1 {
            return Err("Solo Jesters only available in single player".to_string());
        }
        if self.solo_jesters == 0 {
            return Err("No Jesters remaining".to_string());
        }
        
        // Jester can be used in AwaitingPlay OR at start of AwaitingDiscard
        // A solo Jester is allowed before any discard has been chosen.

        self.solo_jesters -= 1;
        self.log(Some(self.current_player_index), LogKind::Jester, Vec::new());
        let refill_to = self.hand_limit();
        let player = &mut self.players[0];

        /* Discard the hand, then refill to the hand limit. */
        self.discard_pile.extend(player.hand.drain(..));
        for _ in 0..refill_to {
            if let Some(card) = self.tavern_deck.pop() {
                player.hand.push(card);
            }
        }

        /* We stay in the current phase. If that phase is AwaitingDiscard the
           fresh hand may still not cover the hit, and with the last Jester now
           spent there is no legal move left - re-run the check so the game ends
           instead of sitting in AwaitingDiscard forever. */
        self.recheck_discard_satisfiable();
        self.check_turn_playable();
        Ok(())
    }

    pub fn play_cards(&mut self, card_indices: Vec<usize>) -> Result<(), String> {
        if let GameStatus::Lost(_) | GameStatus::Won = self.status {
            return Err("Game is already over".to_string());
        }

        if self.phase != TurnPhase::AwaitingPlay {
            return Err("Not currently in play phase".to_string());
        }

        let player = &mut self.players[self.current_player_index];
        /* Validate up front so nothing is removed from the hand unless the
           whole selection is sound. */
        let sorted_indices = validate_hand_indices(&card_indices, player.hand.len())?;

        let played_cards = take_cards(&mut player.hand, &sorted_indices);

        if !Self::is_valid_combo(&played_cards) {
            let player = &mut self.players[self.current_player_index];
            restore_cards(&mut player.hand, &sorted_indices, played_cards);
            return Err("Invalid card combination".to_string());
        }

        /* A card reached the table, so any run of yields is broken. */
        self.consecutive_yields = 0;
        self.play_log.push(PlayRecord {
            player: self.current_player_index,
            cards: played_cards.clone(),
        });
        self.log(Some(self.current_player_index), LogKind::Played, played_cards.clone());

        if played_cards.len() == 1 && played_cards[0].rank == Rank::Joker {
            let formerly_immune_suit = match self.active_enemy {
                Some(ref mut enemy) => {
                    enemy.is_jester_active = true;
                    enemy.card.suit
                }
                None => None,
            };

            /* Only Spades apply retroactively. A spade's shield is an ongoing
               reduction that starts counting the moment immunity drops, while
               Hearts and Diamonds are one-shot effects that already resolved
               (or were blocked) when those cards were played. Clubs doubling is
               explicitly not retroactive either. */
            if formerly_immune_suit == Some(Suit::Spades) {
                let retro_shield: u32 = self.played_cards.iter()
                    .filter(|c| c.suit == Some(Suit::Spades))
                    .map(|c| c.attack_value())
                    .sum();
                self.shield_value += retro_shield as i32;
            }

            self.last_played = Some(played_cards.clone());

            /* The Jester is played to the table like any other card. It joins
               the play area and only reaches the discard pile when the enemy is
               defeated - discarding it immediately let a Hearts heal shuffle it
               back into the Tavern deck mid-fight. */
            self.played_cards.extend(played_cards);

            /* After a Jester, its player picks who goes next. Any player - including
               themselves - so the choice is real at every table size, and at a
               two-player table it is "keep the turn or pass it". Never advance
               the turn automatically.

               Solo tables deal no Jesters, but guard the count anyway so a
               one-player game can never be parked waiting on a choice. */
            if self.players.len() > 1 {
                self.phase = TurnPhase::AwaitingNextPlayer;
            }
            return Ok(());
        }

        let attack_value = Self::calculate_attack_value(&played_cards);
        let suits = self.get_active_suits(&played_cards);

        self.last_played = Some(played_cards.clone());
        self.apply_suit_powers(attack_value, &suits);

        let mut damage = attack_value;
        if suits.contains(&Suit::Clubs) && !self.is_enemy_immune(Suit::Clubs) {
            damage *= 2;
        }

        let enemy_defeated = if let Some(ref mut enemy) = self.active_enemy {
            enemy.current_health -= damage as i32;
            enemy.current_health <= 0
        } else {
            false
        };

        self.played_cards.extend(played_cards);

        if enemy_defeated {
            /* `enemy_defeated` is only ever set inside the `Some` arm above, so
               this cannot be None - but say so in code rather than unwrapping. */
            let Some(enemy) = self.active_enemy.take() else {
                return Err("Active enemy disappeared mid-turn".to_string());
            };
            let exact_kill = enemy.current_health == 0;
            self.last_enemy_fate = Some(if exact_kill { EnemyFate::Tavern } else { EnemyFate::Discard });
            /* Log before the card is moved out into a pile. */
            self.log(None, LogKind::EnemyDefeated, vec![enemy.card.clone()]);
            if exact_kill {
                self.tavern_deck.push(enemy.card);
            } else {
                self.discard_pile.push(enemy.card);
            }
            self.discard_pile.extend(self.played_cards.drain(..));
            self.next_enemy();
            self.check_turn_playable();
            return Ok(());
        }

        self.enter_discard_phase()
    }

    /// Resolve the choice opened by playing a Jester in a 3+ player game:
    /// choose any player (including the Jester's own player) to go next.
    pub fn choose_next_player(&mut self, index: usize) -> Result<(), String> {
        if self.phase != TurnPhase::AwaitingNextPlayer {
            return Err("Not awaiting a next-player choice".to_string());
        }
        if index >= self.players.len() {
            return Err("Invalid player index".to_string());
        }
        self.current_player_index = index;
        self.phase = TurnPhase::AwaitingPlay;
        /* Every path that opens a turn checks that the player can act. Not
           currently reachable - playing the Jester resets the yield streak, so
           a chosen empty-handed player can always still yield - but this is the
           one remaining turn-opening path that didn't check, and one path
           forgetting is exactly how the shielded-attack softlock happened. */
        self.check_turn_playable();
        Ok(())
    }

    pub fn yield_turn(&mut self) -> Result<(), String> {
        if self.phase != TurnPhase::AwaitingPlay {
            return Err("Can only yield during play phase".to_string());
        }
        
        /* Single player cannot yield (Rules). */
        if self.players.len() == 1 {
             return Err("Cannot yield in solo play".to_string());
        }

        /* No yielding when every other player yielded on their most recent
           turn - the table would never make progress. */
        if self.consecutive_yields + 1 >= self.players.len() {
            return Err("Cannot yield: every other player has already yielded".to_string());
        }
        self.consecutive_yields += 1;
        /* Record the yield so the board reflects it. */
        self.last_played = Some(Vec::new());
        self.play_log.push(PlayRecord {
            player: self.current_player_index,
            cards: Vec::new(),
        });
        self.log(Some(self.current_player_index), LogKind::Yielded, Vec::new());

        self.enter_discard_phase()
    }

    fn enter_discard_phase(&mut self) -> Result<(), String> {
        let enemy_attack = if let Some(ref enemy) = self.active_enemy {
            (enemy.base_attack - self.shield_value).max(0)
        } else {
            0
        };

        if enemy_attack > 0 {
            self.phase = TurnPhase::AwaitingDiscard {
                damage_to_take: enemy_attack,
            };
            
            /* Check for loss: can the player satisfy the damage? A solo player
               holding a Jester can still refresh their hand, so hold off. */
            self.recheck_discard_satisfiable();
        } else {
            /* No damage to take - the turn simply passes on. */
            self.advance_turn();
        }
        Ok(())
    }

    pub fn discard_cards(&mut self, card_indices: Vec<usize>) -> Result<(), String> {
        if let TurnPhase::AwaitingDiscard { damage_to_take } = self.phase {
            let player = &mut self.players[self.current_player_index];
            /* Validate up front so a bad selection never disturbs the hand. */
            let sorted_indices = validate_hand_indices(&card_indices, player.hand.len())?;

            let discarded_cards = take_cards(&mut player.hand, &sorted_indices);
            let discard_value: i32 = discarded_cards.iter().map(|c| c.attack_value() as i32).sum();

            if discard_value < damage_to_take {
                let player = &mut self.players[self.current_player_index];
                restore_cards(&mut player.hand, &sorted_indices, discarded_cards);
                return Err(format!("Insufficient discard value: {} < {}", discard_value, damage_to_take));
            } else {
                /* Only log once the discard actually stands - logging before the
                   sufficiency check wrote a phantom entry for every rejection. */
                self.log(Some(self.current_player_index), LogKind::Discarded, discarded_cards.clone());
                self.last_discarded = Some(discarded_cards.clone());
                self.discard_pile.extend(discarded_cards);
                self.advance_turn();
            }
            Ok(())
        } else {
            Err("Not in discard phase".to_string())
        }
    }

    /// Whether this state can be rolled back to `before` without taking back
    /// anything a player has already seen.
    ///
    /// Undo restores a whole earlier state, RNG included, so replaying the
    /// same move afterwards gives the same result - a Hearts heal can't be
    /// re-rolled. What it can't restore is knowledge, so a move that turned
    /// hidden cards face up stays final:
    /// * any card entering a hand (a Diamonds draw, a solo Jester refill) -
    ///   the drawer has seen it, and everyone has seen the hand grow;
    /// * a different enemy (or none) - the next castle card was revealed;
    /// * the game ending.
    ///
    /// A Hearts heal moves cards face down under the Tavern and reveals
    /// nothing, so it can be undone.
    pub fn is_undoable_from(&self, before: &GameState) -> bool {
        if self.status != GameStatus::InProgress || self.players.len() != before.players.len() {
            return false;
        }
        let enemy_id = |s: &GameState| s.active_enemy.as_ref().map(|e| e.card.id);
        if enemy_id(self) != enemy_id(before) {
            return false;
        }
        self.players.iter().zip(&before.players).all(|(now, then)| {
            now.hand.iter().all(|card| then.hand.iter().any(|c| c.id == card.id))
        })
    }

    /// Records in the game log that `player` took a move back. Called on the
    /// state that was just restored.
    pub fn log_undo(&mut self, player: usize) {
        self.log(Some(player), LogKind::Undone, Vec::new());
    }

    /// Test-only wrapper over the private [`GameState::log`], so the cap can be
    /// exercised without making the logger itself part of the public API.
    #[doc(hidden)]
    pub fn log_for_test(&mut self, player: Option<usize>, kind: LogKind, cards: Vec<Card>) {
        self.log(player, kind, cards);
    }

    /// Appends a game-log entry, trimming the oldest once the cap is hit.
    fn log(&mut self, player: Option<usize>, kind: LogKind, cards: Vec<Card>) {
        self.game_log.push(LogEntry { player, kind, cards });
        if self.game_log.len() > GAME_LOG_CAP {
            let excess = self.game_log.len() - GAME_LOG_CAP;
            self.game_log.drain(0..excess);
        }
    }

    /// Total value of a hand when discarded to soak damage (Ace 1, Jester 0,
    /// face cards 10/15/20) - the same scale as [`Card::attack_value`].
    fn hand_value(&self, player_index: usize) -> i32 {
        self.players[player_index]
            .hand
            .iter()
            .map(|c| c.attack_value() as i32)
            .sum()
    }

    /// Ends the game if the current player is facing a hit they cannot pay and
    /// has no Jester left to refresh with. Safe to call repeatedly; it does
    /// nothing outside the discard phase.
    fn recheck_discard_satisfiable(&mut self) {
        let damage_to_take = match self.phase {
            TurnPhase::AwaitingDiscard { damage_to_take } => damage_to_take,
            _ => return,
        };
        if self.solo_jesters > 0 || self.status != GameStatus::InProgress {
            return;
        }
        if self.hand_value(self.current_player_index) < damage_to_take {
            self.status = GameStatus::Lost(format!("Cannot satisfy {} damage.", damage_to_take));
        }
    }

    /// Ends the game if whoever's turn it now is cannot legally act.
    ///
    /// The table loses when the current player has no legal play and cannot
    /// yield. A solo player has no yield, so an empty hand with no Jester
    /// left is terminal. At a full table an empty-handed player can normally
    /// still yield - unless everyone else already yielded, which is the one
    /// case where they are genuinely stuck.
    fn check_turn_playable(&mut self) {
        if self.status != GameStatus::InProgress {
            return;
        }
        if !self.players[self.current_player_index].hand.is_empty() {
            return;
        }

        if self.players.len() == 1 {
            if self.solo_jesters == 0 {
                self.status = GameStatus::Lost("Out of cards and Jesters.".to_string());
            }
            return;
        }

        if self.consecutive_yields + 1 >= self.players.len() {
            self.status = GameStatus::Lost("No cards to play and unable to yield.".to_string());
        }
    }

    /// Hands the turn to the next player and opens their play phase.
    ///
    /// Every path that ends a turn goes through here so the can-they-actually-move
    /// check cannot be forgotten. It was previously duplicated at each site and
    /// missing from one of them: when a shield cancelled the enemy's attack
    /// entirely, the discard step was skipped, and with it the only loss check
    /// on that path - handing the turn back to a solo player with an empty hand
    /// and no Jester, with no game over.
    fn advance_turn(&mut self) {
        self.current_player_index = (self.current_player_index + 1) % self.players.len();
        self.phase = TurnPhase::AwaitingPlay;
        self.check_turn_playable();
    }

    /// Whether `cards` form a legal play.
    ///
    /// Public and free of `self` because it is a pure question about cards,
    /// and because `frontend/src/gameLogic.ts` re-implements it to grey out
    /// illegal selections — the two are checked against a shared fixture in
    /// `shared/rule-fixtures.json`, which needs to call this directly.
    pub fn is_valid_combo(cards: &[Card]) -> bool {
        if cards.len() == 1 {
            return true;
        }

        // Animal Companion pairing
        if cards.len() == 2 {
            let has_ace = cards.iter().any(|c| c.rank == Rank::Ace);
            if has_ace {
                // One must be an Ace, the other can be anything except Joker (checked in play_cards)
                return cards.iter().all(|c| c.rank != Rank::Joker);
            }
        }

        // Sets (2, 3, or 4 of same rank, total <= 10)
        let first_rank = cards[0].rank;
        let same_rank = cards.iter().all(|c| c.rank == first_rank);
        let total: u32 = cards.iter().map(|c| c.attack_value()).sum();

        if same_rank && total <= 10 && cards.len() >= 2 && cards.len() <= 4 {
            // Only number cards form sets.
            // Jacks/Queens/Kings are 10+, so they can't be in a set summing to <= 10 anyway.
            return matches!(first_rank, Rank::Number(_));
        }

        false
    }

    /// Total attack value of a play, before suit powers. Mirrored in
    /// `gameLogic.ts` and covered by the shared fixture.
    pub fn calculate_attack_value(cards: &[Card]) -> u32 {
        cards.iter().map(|c| c.attack_value()).sum()
    }

    fn get_active_suits(&self, cards: &[Card]) -> Vec<Suit> {
        let mut suits = Vec::new();
        for card in cards {
            if let Some(suit) = card.suit {
                if !suits.contains(&suit) {
                    suits.push(suit);
                }
            }
        }
        suits
    }

    fn is_enemy_immune(&self, suit: Suit) -> bool {
        self.active_enemy.as_ref().map_or(false, |e| e.is_immune(suit))
    }

    fn apply_suit_powers(&mut self, attack_value: u32, suits: &[Suit]) {
        let mut resolved_suits = suits.to_vec();
        /* Total order, so Hearts always resolves before Diamonds regardless of
           which other suits were played alongside them. */
        resolved_suits.sort_by_key(|&s| suit_resolution_order(s));

        for suit in resolved_suits {
            if self.is_enemy_immune(suit) {
                continue;
            }
            match suit {
                Suit::Hearts => {
                    shuffle(&mut self.discard_pile, &mut self.rng);
                    self.last_discarded = None;
                    for _ in 0..attack_value {
                        if let Some(card) = self.discard_pile.pop() {
                            self.tavern_deck.insert(0, card);
                        }
                    }
                }
                Suit::Diamonds => {
                    let player_count = self.players.len();
                    let mut drawer_offset = 0;
                    for _ in 0..attack_value {
                        let mut found_drawer = false;
                        for i in 0..player_count {
                            let idx = (self.current_player_index + drawer_offset + i) % player_count;
                            let max_hand = self.hand_limit();
                            if self.players[idx].hand.len() < max_hand {
                                if let Some(card) = self.tavern_deck.pop() {
                                    self.players[idx].hand.push(card);
                                    drawer_offset = (drawer_offset + i + 1) % player_count;
                                    found_drawer = true;
                                    break;
                                }
                            }
                        }
                        if !found_drawer { break; } // Deck empty or all hands full
                    }
                }
                Suit::Spades => {
                    self.shield_value += attack_value as i32;
                }
                Suit::Clubs => {}
            }
        }
    }

    /// Named distinctly from the `max_hand_size` field so `self.max_hand_size`
    /// and `self.hand_limit()` can no longer be confused for one another.
    fn hand_limit(&self) -> usize {
        hand_limit_for(self.players.len() as u32)
    }
}
