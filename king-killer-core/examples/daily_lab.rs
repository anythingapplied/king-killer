//! Run with --release. No arguments benchmarks all rules. Pass a rule and
//! seed to play, optionally followed by "solve" to inspect the winning lines.
use king_killer_core::*;
use std::io::{self, Write};

use king_killer_core::lab::*;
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
