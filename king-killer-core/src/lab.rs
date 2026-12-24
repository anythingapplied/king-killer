//! Short, stateless two-King encounters for the puzzle lab.
use crate::*;
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Rule {
    Standard,
    Exact,
    Carry,
    Alternate,
    Precision,
}
pub const RULES: [Rule; 5] = [
    Rule::Standard,
    Rule::Exact,
    Rule::Carry,
    Rule::Alternate,
    Rule::Precision,
];

pub fn cards(hand: &[Card]) -> String {
    hand.iter()
        .map(|c| {
            format!(
                "{}{}",
                match c.rank {
                    Rank::Number(n) => n.to_string(),
                    Rank::Ace => "A".into(),
                    Rank::Jack => "J".into(),
                    Rank::Queen => "Q".into(),
                    _ => "K".into(),
                },
                ["♥", "♦", "♣", "♠"][c.suit.unwrap() as usize]
            )
        })
        .collect::<Vec<_>>()
        .join(" ")
}

// Only 2♦ can draw. Hearts are blocked until Diamonds become immune.
// With seven cards, even an Ace pairing draws in full. Each possible pair
// represents two indistinguishable orders; no subsequent draw is possible.
pub fn deal(seed: u64) -> GameState {
    use Suit::*;
    let mut g = GameState::new_with_seed(seed, 1);
    let mut rng = GameRng::new(seed);
    let mut pool = vec![];
    for suit in [Clubs, Spades, Hearts] {
        for n in 1..=12 {
            let rank = match n {
                1 => Rank::Ace,
                11 => Rank::Jack,
                12 => Rank::Queen,
                _ => Rank::Number(n),
            };
            pool.push(Card::new(suit, rank, pool.len() as u32 + 10));
        }
    }
    rng.shuffle(&mut pool);
    g.players[0].hand = pool.split_off(pool.len() - 6);
    g.players[0]
        .hand
        .push(Card::new(Diamonds, Rank::Number(2), 2));
    g.tavern_deck = pool.split_off(pool.len() - 3);
    g.discard_pile = pool;
    g.solo_jesters = 0;
    g.castle_deck = vec![
        Card::new(Diamonds, Rank::King, 1),
        Card::new(Hearts, Rank::King, 3),
    ];
    g.next_enemy();
    g.active_enemy.as_mut().unwrap().current_health = 10 + rng.pick(21).unwrap() as i32;
    g.game_log.clear();
    g
}

pub struct Move {
    indices: Vec<usize>,
    pub label: String,
    priority: i32,
    pub outcomes: Vec<GameState>,
}
pub fn moves(g: &GameState, rule: Rule) -> Vec<Move> {
    let h = &g.players[0].hand;
    let e = g.active_enemy.as_ref().unwrap();
    let mut out = vec![];
    for mask in 1..1usize << h.len() {
        let ix: Vec<_> = (0..h.len()).filter(|i| mask & (1 << i) != 0).collect();
        let cs: Vec<_> = ix.iter().map(|&i| h[i]).collect();
        let value = GameState::calculate_attack_value(&cs) as i32;
        let mut s;
        let priority;
        let mut count = 1;
        if let TurnPhase::AwaitingDiscard { damage_to_take: d } = g.phase {
            if value < d {
                continue;
            }
            s = g.clone();
            s.discard_cards(ix.clone()).unwrap();
            priority = -value;
        } else {
            if !GameState::is_valid_combo(&cs) {
                continue;
            }
            if rule == Rule::Alternate
                && g.play_log
                    .last()
                    .is_some_and(|p| p.cards.iter().any(|a| cs.iter().any(|b| a.suit == b.suit)))
            {
                continue;
            }
            let damage = value
                * if cs.iter().any(|c| c.suit == Some(Suit::Clubs)) {
                    2
                } else {
                    1
                };
            if matches!(rule, Rule::Exact | Rule::Precision) && damage > e.current_health {
                continue;
            }
            priority = damage.min(e.current_health) * 100 - damage;
            if e.card.suit == Some(Suit::Hearts)
                && cs.iter().any(|c| c.suit == Some(Suit::Diamonds))
            {
                count = if cs.len() == 2 { 1 } else { 3 };
            }
            s = g.clone();
            s.play_cards(ix.clone()).unwrap();
            if matches!(rule, Rule::Carry | Rule::Precision)
                && g.castle_deck.len() > s.castle_deck.len()
            {
                s.shield_value = g.shield_value
                    + if cs.iter().any(|c| c.suit == Some(Suit::Spades)) {
                        value
                    } else {
                        0
                    };
            }
        }
        let mut outcomes = vec![s];
        for shift in 1..count {
            let mut alt = g.clone();
            alt.tavern_deck.rotate_left(shift);
            alt.play_cards(ix.clone()).unwrap();
            outcomes.push(alt);
        }
        out.push(Move {
            indices: ix,
            label: cards(&cs),
            priority,
            outcomes,
        });
    }
    out.sort_by_key(|m| -m.priority);
    out
}
pub fn wins(g: &GameState, r: Rule, greedy: bool) -> bool {
    match g.status {
        GameStatus::Won => true,
        GameStatus::Lost(_) => false,
        _ => moves(g, r)
            .iter()
            .take(if greedy { 1 } else { usize::MAX })
            .any(|m| safe(m, r, greedy)),
    }
}
pub fn safe(m: &Move, r: Rule, greedy: bool) -> bool {
    m.outcomes.iter().all(|s| wins(s, r, greedy))
}
pub fn resolve(m: &Move, r: Rule) -> GameState {
    let first = &m.outcomes[0];
    if m.outcomes.len() == 1 {
        return first.clone();
    }
    m.outcomes
        .iter()
        .find(|s| !wins(s, r, false))
        .unwrap_or(first)
        .clone()
}

// Replay a short path from scratch so tabs, retries and undo need no server state.
pub fn browser(mut g: GameState, r: Rule, path: &str) -> Result<GameState, String> {
    for step in path.split('.').filter(|s| !s.is_empty()) {
        let discard = matches!(g.phase, TurnPhase::AwaitingDiscard { .. });
        let prefix = if discard { "d" } else { "p" };
        let digits = step.strip_prefix(prefix).ok_or("Wrong phase")?;
        if g.status != GameStatus::InProgress {
            return Err("Encounter finished".into());
        }
        let ms = moves(&g, r);
        let m = ms
            .iter()
            .find(|m| m.indices.iter().map(usize::to_string).collect::<String>() == digits)
            .ok_or_else(|| {
                match r {
                    Rule::Exact | Rule::Precision if !discard => "You must kill each King exactly.",
                    Rule::Alternate if !discard => "Do not repeat a suit against the same King.",
                    _ => "Invalid card selection.",
                }
                .to_owned()
            })?;
        g = resolve(m, r);
        if g.status == GameStatus::InProgress && moves(&g, r).is_empty() {
            g.status =
                GameStatus::Lost("No legal moves remain under this challenge’s rules.".into());
        }
    }
    g.tavern_deck.sort_by_key(|c| c.id);
    Ok(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn carry_rewards_sacrificing_an_immediate_kill() {
        let g = deal(24);
        let ms = moves(&g, Rule::Carry);
        let winning: Vec<_> = ms
            .iter()
            .filter(|m| safe(m, Rule::Carry, false))
            .map(|m| m.label.as_str())
            .collect();
        assert_eq!(winning, ["9♠"]);
        let kill = ms.iter().find(|m| m.label == "6♣").unwrap();
        assert!(kill.outcomes[0].castle_deck.is_empty());
        assert!(!safe(kill, Rule::Carry, false));
    }

    #[test]
    fn a_good_draw_is_insufficient_for_a_guarantee() {
        let ms = moves(&deal(34), Rule::Standard);
        let draw = ms.iter().find(|m| m.label == "2♦").unwrap();
        let mut hands: Vec<_> = draw
            .outcomes
            .iter()
            .map(|g| {
                let mut ids: Vec<_> = g.players[0].hand.iter().map(|c| c.id).collect();
                ids.sort();
                ids
            })
            .collect();
        hands.sort();
        hands.dedup();
        assert_eq!(hands.len(), 3);
        assert!(draw.outcomes.iter().any(|g| wins(g, Rule::Standard, false)));
        assert!(!safe(draw, Rule::Standard, false));
        let pair = ms.iter().find(|m| m.label == "2♥ 2♦").unwrap();
        assert_eq!(pair.outcomes[0].players[0].hand.len(), 8);
        assert!(safe(pair, Rule::Standard, false));
    }

    #[test]
    fn shield_includes_the_killing_blow() {
        let ms = moves(&deal(152), Rule::Carry);
        let kill = ms.iter().find(|m| m.label == "Q♠ A♣").unwrap();
        assert_eq!(kill.outcomes[0].shield_value, 16);
    }
}
