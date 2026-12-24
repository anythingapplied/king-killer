//! No room, identity or database. Each request replays a bounded list of moves.
use axum::Json;
use king_killer_core::{
    GameState,
    lab::{Rule, browser, deal},
};

#[derive(serde::Deserialize)]
pub struct Puzzle {
    rule: String,
    seed: u64,
    path: String,
}

pub async fn play(Json(p): Json<Puzzle>) -> Json<Result<GameState, String>> {
    let rule = match (p.rule.as_str(), p.seed) {
        ("precision", 18 | 33 | 65 | 99) => Rule::Precision,
        ("carry", 24 | 117 | 151 | 182 | 202) => Rule::Carry,
        ("standard", 34 | 181 | 14 | 127) => Rule::Standard,
        ("exact", 201 | 279 | 118 | 0) => Rule::Exact,
        ("alternate", 207 | 48 | 112 | 239) => Rule::Alternate,
        _ => return Json(Err("Unknown puzzle".into())),
    };
    if p.path.len() > 120 || p.path.split_terminator('.').count() > 12 {
        return Json(Err("Invalid moves".into()));
    }
    Json(
        tokio::task::spawn_blocking(move || browser(deal(p.seed), rule, &p.path))
            .await
            .unwrap_or_else(|_| Err("Puzzle unavailable".into())),
    )
}
