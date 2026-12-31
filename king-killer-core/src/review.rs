//! Judges a finished game: its best move (the play of the game) and its worst.
//!
//! A move is judged by the table's chance of winning after it, compared with
//! the other moves that player could have made. The chance is measured: the
//! hidden cards are re-dealt many times (`bot::imagine`), the move is made,
//! and the bot plays every seat to the end; the chance is the share it wins.
//! So a move is judged on what the player could know, not on how the cards
//! happened to fall, and "chance" means with good play from there on.
//!
//! * The best move beat that player's next best option by the most, and there
//!   were at least two others to choose from.
//! * The worst move fell furthest behind the best option they had.
//!
//! Jesters are left out. Playing one, a solo player's Jester and choosing who
//! goes next after one are strong enough to win most comparisons, so such a
//! move is never judged, and never offered as the better option. Once a move
//! is made, the bot still plays Jesters as usual to finish the game.
//!
//! Two passes keep it quick: a rough look at every move finds the likely
//! ones, then only those are measured closely, with fresh deals so that a
//! lucky first look doesn't count twice. The effort below was set by comparing
//! several levels on 40 games: twice the work found moves no better or worse
//! than these, and the live server's processor is small. The same game always
//! gets the same review.
//!
//! # Changes
//!
//! * 2026-12-23: Created, for the play of the game.
//! * 2026-12-30: Jester moves are left out of the judging (`REVIEW_METHOD` 2).

use crate::bot::{Bot, KnownCards, Move, imagine};
use crate::{Card, GameRng, GameState, Rank};

/// Bump whenever this file, or the bot, changes in a way that could change a
/// review: stored reviews made another way are then made again.
pub const REVIEW_METHOD: u32 = 2;

/// Options weighed for each move: the bot's favourites, plus the move made.
const OPTIONS: usize = 3;
/// Deals played out for each option in the first, rough pass.
const ROUGH_DEALS: usize = 25;
/// Moves from each end of the rough ranking that get a close look.
const FINALISTS: usize = 3;
/// Deals played out for each option of a finalist.
const CLOSE_DEALS: usize = 150;
/// A smaller difference than this (5 points in 100) could be chance, so the
/// move isn't called good or bad for it.
const NOTABLE: f64 = 0.05;
/// A best move needs at least this many options. With only one other thing to
/// do - often one that loses on the spot - the move was forced, not clever.
const REAL_CHOICE: usize = 3;

/// A move and the table's chance of winning after it, from 0 to 1.
#[derive(Debug, Clone, PartialEq)]
pub struct Outcome {
    pub action: Move,
    /// The cards it used.
    pub cards: Vec<Card>,
    pub chance: f64,
}

/// One judged move.
#[derive(Debug, Clone, PartialEq)]
pub struct Verdict {
    /// Its position in the moves given to [`review`].
    pub index: usize,
    /// The seat that made it.
    pub player: usize,
    pub made: Outcome,
    /// The best of that player's other options.
    pub other: Outcome,
}

impl Verdict {
    /// How much better the move was than the best alternative; negative when
    /// it was worse.
    fn margin(&self) -> f64 {
        self.made.chance - self.other.chance
    }
}

/// The two moves worth pointing out. Either is `None` when no move stood out.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Review {
    pub best: Option<Verdict>,
    pub worst: Option<Verdict>,
}

/// A moment in the game where the player had a choice.
struct Decision {
    index: usize,
    before: GameState,
    known: KnownCards,
    /// The move made comes first.
    options: Vec<Move>,
}

/// Reviews the game that `moves` played from the deal `start`. Moves that
/// were taken back must be left out.
///
/// Takes a second or more of solid work, so call it off the request path.
///
/// # Errors
/// If a move isn't legal: the moves don't belong to this deal.
pub fn review(start: &GameState, moves: &[Move]) -> Result<Review, String> {
    let bot = Bot::for_players(start.players.len());
    let decisions = decisions(&bot, start, moves)?;

    let mut rough: Vec<(f64, &Decision)> = decisions.iter().map(|d| (judge(&bot, d, ROUGH_DEALS, 1).margin(), d)).collect();
    rough.sort_by(|a, b| b.0.total_cmp(&a.0));
    let close = |finalists: &[(f64, &Decision)]| -> Vec<Verdict> {
        finalists.iter().map(|(_, decision)| judge(&bot, decision, CLOSE_DEALS, 2)).collect()
    };
    let real: Vec<(f64, &Decision)> = rough.iter().filter(|(_, d)| d.options.len() >= REAL_CHOICE).copied().collect();
    let top = close(&real[..real.len().min(FINALISTS)]);
    let bottom = close(&rough[rough.len().saturating_sub(FINALISTS)..]);

    let by_margin = |a: &Verdict, b: &Verdict| a.margin().total_cmp(&b.margin());
    Ok(Review {
        best: top.into_iter().max_by(by_margin).filter(|v| v.margin() >= NOTABLE),
        worst: bottom.into_iter().min_by(by_margin).filter(|v| v.margin() <= -NOTABLE),
    })
}

/// Every point in the game where there was more than one thing to do, Jester
/// moves left out.
fn decisions(bot: &Bot, start: &GameState, moves: &[Move]) -> Result<Vec<Decision>, String> {
    let mut game = start.clone();
    let mut known = KnownCards::default();
    let mut found = Vec::new();
    for (index, made) in moves.iter().enumerate() {
        if !uses_jester(made, &made.cards(&game)) {
            let mut options = vec![made.clone()];
            // The bot's favourites once Jester moves are set aside; the whole
            // list is scored anyway, so asking for all of it costs nothing.
            let favourites = bot.shortlist(&game, usize::MAX).into_iter().filter(|option| !uses_jester(option, &option.cards(&game)));
            options.extend(favourites.take(OPTIONS).filter(|option| !same_move(option, made)));
            if options.len() > 1 {
                found.push(Decision { index, before: game.clone(), known: known.clone(), options });
            }
        }
        known.apply(&mut game, made).map_err(|error| format!("move {index} doesn't fit this game: {error}"))?;
    }
    Ok(found)
}

/// Whether a move, using `cards` from the hand, plays or discards a Jester, is
/// a solo player's Jester, or chooses who goes next after one.
fn uses_jester(action: &Move, cards: &[Card]) -> bool {
    matches!(action, Move::SoloJester | Move::NextPlayer(_)) || cards.iter().any(|card| card.rank == Rank::Joker)
}

/// Whether two moves are the same, whatever order the cards were picked in.
fn same_move(a: &Move, b: &Move) -> bool {
    let sorted = |cards: &[usize]| {
        let mut cards = cards.to_vec();
        cards.sort_unstable();
        cards
    };
    match (a, b) {
        (Move::Play(a), Move::Play(b)) | (Move::Discard(a), Move::Discard(b)) => sorted(a) == sorted(b),
        _ => a == b,
    }
}

/// Measures every option of a decision over the same `deals` imagined games,
/// so luck in the deals favours none of them. `pass` picks a fresh set.
fn judge(bot: &Bot, decision: &Decision, deals: usize, pass: u64) -> Verdict {
    let Decision { index, before, known, options } = decision;
    let mut seeds = GameRng::new(before.seed ^ (*index as u64) << 8 ^ pass);
    let mut wins = vec![0usize; options.len()];
    for _ in 0..deals {
        let dream = imagine(before, known, seeds.next_u64());
        for (won, option) in wins.iter_mut().zip(options) {
            let mut game = dream.clone();
            // Legal on the real table, so legal here: only hidden cards differ.
            if option.apply(&mut game).is_ok() && bot.play_out(&mut game) {
                *won += 1;
            }
        }
    }
    let mut measured = options.iter().zip(wins).map(|(action, won)| Outcome {
        action: action.clone(),
        cards: action.cards(before),
        chance: won as f64 / deals as f64,
    });
    let made = measured.next().expect("the move made is always an option");
    let other = measured.max_by(|a, b| a.chance.total_cmp(&b.chance)).expect("a decision has at least two options");
    Verdict { index: *index, player: before.current_player_index, made, other }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Enemy, GameStatus, Rank, Suit};

    /// The bot's own game, as a deal and its moves.
    fn bot_game(seed: u64, players: u32) -> (GameState, Vec<Move>, GameState) {
        let start = GameState::new_with_seed(seed, players);
        let bot = Bot::for_players(players as usize);
        let (mut game, mut moves) = (start.clone(), Vec::new());
        while let Some(next) = bot.choose(&game) {
            next.apply(&mut game).unwrap();
            moves.push(next);
        }
        (start, moves, game)
    }

    /// The last enemy, a King of Clubs with 9 health left and 20 attack,
    /// facing seat 0 holding `hand`.
    fn against_the_king(players: u32, hand: Vec<Card>) -> GameState {
        let mut game = GameState::new_with_seed(3, players);
        let mut king = Enemy::new(Card::new(Suit::Clubs, Rank::King, 1));
        king.current_health = 9;
        game.active_enemy = Some(king);
        game.castle_deck.clear();
        game.current_player_index = 0;
        game.players[0].hand = hand;
        game
    }

    /// Two players. Seat 0 can finish the King with the 9 of Spades; its
    /// other cards can't pay for the attack that follows anything else.
    fn last_stand() -> GameState {
        against_the_king(2, vec![
            Card::new(Suit::Hearts, Rank::Number(2), 301),
            Card::new(Suit::Spades, Rank::Number(9), 302),
            Card::new(Suit::Hearts, Rank::Number(3), 303),
        ])
    }

    /// Four players. Seat 0 holds a Jester and the 2 of Hearts: the 2 or a
    /// yield leaves it facing the attack with nothing to pay, while the Jester
    /// skips the attack and hands the King to someone who can likely finish it.
    fn jester_stand() -> GameState {
        against_the_king(4, vec![Card::joker(401), Card::new(Suit::Hearts, Rank::Number(2), 402)])
    }

    #[test]
    fn jester_moves_are_never_judged_or_suggested() {
        let game = jester_stand();
        // Without the Jester both options lose, so nothing stands out.
        assert_eq!(review(&game, &[Move::Play(vec![1])]).unwrap(), Review::default(), "the Jester isn't offered as better");
        assert_eq!(review(&game, &[Move::Yield]).unwrap(), Review::default());
        // Playing it, and choosing who goes next, aren't judged at all.
        assert_eq!(review(&game, &[Move::Play(vec![0]), Move::NextPlayer(1)]).unwrap(), Review::default());
        // Nor is a solo player's Jester.
        assert_eq!(review(&GameState::new_with_seed(5, 1), &[Move::SoloJester]).unwrap(), Review::default());
    }

    #[test]
    fn a_blunder_that_loses_the_game_is_the_worst_move() {
        let review = review(&last_stand(), &[Move::Play(vec![0])]).unwrap();
        let worst = review.worst.expect("throwing the game away stands out");
        assert_eq!((worst.index, worst.player), (0, 0));
        assert_eq!(worst.made.chance, 0.0, "it can't pay for the attack");
        assert_eq!(worst.made.cards[0].id, 301);
        assert_eq!(worst.other.action, Move::Play(vec![1]), "the 9 wins on the spot");
        assert_eq!(worst.other.chance, 1.0);
        assert_eq!(review.best, None, "a losing move isn't also the best one");
    }

    #[test]
    fn the_only_winning_move_is_the_best_move() {
        let review = review(&last_stand(), &[Move::Play(vec![1])]).unwrap();
        let best = review.best.expect("winning on the spot stands out");
        assert_eq!((best.index, best.made.chance), (0, 1.0));
        assert!(best.other.chance < 0.5, "nothing else came close: {}", best.other.chance);
        assert_eq!(review.worst, None);
    }

    #[test]
    fn the_better_of_two_moves_is_not_called_the_best() {
        // One card and a yield: playing the 9 wins, but it was hardly a choice.
        let mut game = last_stand();
        game.players[0].hand = vec![game.players[0].hand[1]];
        assert_eq!(review(&game, &[Move::Play(vec![0])]).unwrap(), Review::default());
        // Passing it up is still a mistake.
        let worst = review(&game, &[Move::Yield]).unwrap().worst.expect("yielding loses at once");
        assert_eq!((worst.made.chance, worst.other.chance), (0.0, 1.0));
    }

    #[test]
    fn a_forced_move_is_never_judged() {
        let mut game = last_stand();
        game.players[0].hand.truncate(1);
        game.consecutive_yields = 1; // so a yield isn't allowed either
        assert_eq!(review(&game, &[Move::Play(vec![0])]).unwrap(), Review::default());
        assert_eq!(review(&game, &[]).unwrap(), Review::default(), "no moves, nothing to judge");
    }

    #[test]
    fn the_order_cards_were_picked_in_does_not_matter() {
        assert!(same_move(&Move::Play(vec![2, 0]), &Move::Play(vec![0, 2])));
        assert!(!same_move(&Move::Play(vec![2, 0]), &Move::Discard(vec![0, 2])));
        assert!(!same_move(&Move::Play(vec![2]), &Move::Play(vec![0])));
        assert!(same_move(&Move::Yield, &Move::Yield));
    }

    #[test]
    fn moves_from_another_deal_are_refused() {
        let (start, _, _) = bot_game(11, 3);
        assert!(review(&start, &[Move::Discard(vec![0])]).unwrap_err().contains("move 0"));
    }

    #[test]
    fn whole_games_of_every_size_are_reviewed() {
        for players in 1..=4 {
            let (start, moves, end) = bot_game(21, players);
            assert_ne!(end.status, GameStatus::InProgress);
            let first = review(&start, &moves).unwrap();
            if players == 4 {
                assert_eq!(first, review(&start, &moves).unwrap(), "the same game, the same review");
            }
            for verdict in first.best.iter().chain(&first.worst) {
                assert!(verdict.index < moves.len());
                for outcome in [&verdict.made, &verdict.other] {
                    assert!(!uses_jester(&outcome.action, &outcome.cards), "a Jester move was judged: {outcome:?}");
                }
                assert_eq!(verdict.made.action, moves[verdict.index]);
                assert!((0.0..=1.0).contains(&verdict.made.chance) && (0.0..=1.0).contains(&verdict.other.chance));
            }
            if let Some(best) = &first.best {
                assert!(best.made.chance > best.other.chance);
            }
            if let Some(worst) = &first.worst {
                assert!(worst.made.chance < worst.other.chance);
            }
        }
    }
}
