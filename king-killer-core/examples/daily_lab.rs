//! Run with --release. No arguments benchmarks all rules. Pass a rule and
//! seed to play, optionally followed by "solve" to inspect the winning lines.
use king_killer_core::*;
use std::io::{self, Write};

#[derive(Clone, Copy, Debug, PartialEq)]
enum Rule {
    Standard,
    Exact,
    Carry,
    Alternate,
    Precision,
}
const RULES: [Rule; 5] = [
    Rule::Standard,
    Rule::Exact,
    Rule::Carry,
    Rule::Alternate,
    Rule::Precision,
];

fn cards(hand: &[Card]) -> String {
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
fn deal(seed: u64) -> GameState {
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

struct Move {
    indices: Vec<usize>,
    label: String,
    priority: i32,
    outcomes: Vec<GameState>,
}
fn moves(g: &GameState, rule: Rule) -> Vec<Move> {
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
fn wins(g: &GameState, r: Rule, greedy: bool) -> bool {
    match g.status {
        GameStatus::Won => true,
        GameStatus::Lost(_) => false,
        _ => moves(g, r)
            .iter()
            .take(if greedy { 1 } else { usize::MAX })
            .any(|m| safe(m, r, greedy)),
    }
}
fn safe(m: &Move, r: Rule, greedy: bool) -> bool {
    m.outcomes.iter().all(|s| wins(s, r, greedy))
}
fn play(mut g: GameState, r: Rule, solve: bool) {
    while g.status == GameStatus::InProgress {
        let e = g.active_enemy.as_ref().unwrap();
        println!(
            "{} HP {} shield {} | {} | {:?}",
            cards(&[e.card]),
            e.current_health,
            g.shield_value,
            cards(&g.players[0].hand),
            g.phase
        );
        let ms = moves(&g, r);
        if ms.is_empty() {
            println!("No legal move");
            return;
        }
        let mut best = None;
        for (i, m) in ms.iter().enumerate() {
            let good = solve && safe(m, r, false);
            if good && best.is_none() {
                best = Some(i)
            }
            if i > 0 && i % 6 == 0 {
                println!()
            }
            print!("{}{} [{}]  ", i + 1, if good { "*" } else { "" }, m.label);
        }
        println!();
        let i = if solve {
            let Some(i) = best else {
                println!("No guaranteed win");
                return;
            };
            i
        } else {
            print!("Move (number, Enter to quit) > ");
            io::stdout().flush().unwrap();
            let mut line = String::new();
            io::stdin().read_line(&mut line).unwrap();
            if line.trim().is_empty() {
                return;
            }
            match line.trim().parse::<usize>() {
                Ok(i) if i > 0 && i <= ms.len() => i - 1,
                _ => continue,
            }
        };
        let m = &ms[i];
        println!("=> {}", m.label);
        g = resolve(m, r);
    }
    println!("{:?}", g.status);
}

fn resolve(m: &Move, r: Rule) -> GameState {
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
fn browser(mut g: GameState, r: Rule, path: &str) -> Result<GameState, String> {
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

fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        let r = RULES
            .into_iter()
            .find(|r| format!("{r:?}").eq_ignore_ascii_case(&args[0]))
            .expect("standard, exact, carry, alternate or precision");
        let g = deal(args[1].parse().unwrap());
        if args.get(2).is_some_and(|a| a == "browser") {
            println!(
                "{}",
                serde_json::to_string(&browser(g, r, &args[3])).unwrap()
            );
            return;
        }
        let mut t = g.tavern_deck.clone();
        t.sort_by_key(|c| c.id);
        println!(
            "{r:?} | K♥ then K♦ | Tavern in arbitrary order: {}",
            cards(&t)
        );
        play(g, r, args.get(2).is_some_and(|a| a == "solve"));
        return;
    }
    for r in RULES {
        let (mut solved, mut greedy, mut unique, mut different) = (0, 0, 0, 0);
        let mut traps = 0;
        let mut risky = vec![];
        let mut deeper = 0;
        let mut unusual = vec![];
        let mut examples = vec![];
        for seed in 0..300 {
            let g = deal(seed);
            let ms = moves(&g, r);
            let good: Vec<_> = ms.iter().filter(|m| safe(m, r, false)).collect();
            if good.is_empty() {
                continue;
            }
            solved += 1;
            let draw = ms.iter().find(|m| m.label == "2♦").unwrap();
            let pairs = draw.outcomes.iter().filter(|o| wins(o, r, false)).count();
            if pairs == 1 || pairs == 2 {
                traps += 1;
                if risky.len() < 6 {
                    risky.push(seed)
                }
            }
            greedy += wins(&g, r, true) as usize;
            if good.len() == 1 {
                unique += 1;
                if good[0].label != ms[0].label {
                    different += 1;
                    if !safe(good[0], r, true) {
                        deeper += 1;
                        // Reject the two recurring shortcuts as well.
                        let high = g.players[0]
                            .hand
                            .iter()
                            .filter(|c| c.suit == Some(Suit::Spades))
                            .map(Card::attack_value)
                            .max();
                        let high_spade = g.players[0].hand.iter().any(|c| {
                            c.suit == Some(Suit::Spades)
                                && Some(c.attack_value()) == high
                                && cards(&[*c]) == good[0].label
                        });
                        if !high_spade && !good[0].label.contains('♦') {
                            unusual.push(seed);
                        }
                        if examples.len() >= 10 {
                            continue;
                        }
                        examples.push((seed, good[0].label.clone()))
                    }
                }
            }
        }
        println!(
            "{r:?} solved {solved} greedy {greedy} unique {unique} unique non-greedy {different} deeper {deeper} {examples:?} draw traps {traps} {risky:?} unusual {unusual:?}"
        );
    }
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
