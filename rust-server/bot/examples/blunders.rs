//! The blunder detector on recorded games: `docs/pesquisa/blunder-notebook.md`'s P and S, and the attack
//! cards spent per turn of the round, for each bot decision of a game played against humans.
//!
//! Usage (from the repo root):
//!   cargo run --release -p goa2-bot --example blunders -- <replay.jsonl[.gz]>...
//!
//! Each game is redone with the engine's replay code (the offer filter on for every seat, as the live
//! server has it for its bots). Who is a bot: a hero with no `input` record without `"automatic": true`
//! (the human yardstick's rule). At each bot decision the detectors of `goa2_bot::blunder` run on the
//! state the bot saw, through the same `Tracker` the league uses, and the example prints what they flag:
//!
//! - `aimless`: an attack card committed with nothing to hit, and the cards of the hand that moved more
//!   hexes or had a skill that does something;
//! - `P`: that card then spent on a plain move;
//! - `S`: a skill played that changed nothing;
//! - `R1`: at the end of round 1, where each team's heroes stand (the battle zone is cut in three bands
//!   across the lane, A, B and C) and how many bands the team covers;
//! - `J`: the turns a bot ended on a jungle tile that no tile outside the jungle touches (a pocket).
//!
//! Then the counts of the game and, at the end, of all of them: P and S, R1 and J, and per turn of the
//! round the share of the cards committed that were attack cards (gold and red).

use flate2::read::GzDecoder;
use goa2::data::heroes;
use goa2::domain::board::{Board, Team};
use goa2::domain::state::{Game, State};
use goa2::engine::replay;
use goa2::engine::session::{GameOptions, selection_from_json};
use goa2_bot::agent::{Answer, Move, Plan};
use goa2_bot::behaviour::{Behaviour, Note, TURNS, Tracker};
use goa2_bot::blunder::Better;
use goa2_bot::driver::Observer;
use goa2_bot::flanks::Flanks;
use goa2_bot::thumb::hero_positions;
use serde_json::Value;
use std::io::Read;

fn read(path: &str) -> Result<String, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{path}: {e}"))?;
    if path.ends_with(".gz") {
        let mut text = String::new();
        GzDecoder::new(&bytes[..])
            .read_to_string(&mut text)
            .map_err(|e| format!("{path}: {e}"))?;
        Ok(text)
    } else {
        String::from_utf8(bytes).map_err(|e| format!("{path}: {e}"))
    }
}

fn is_automatic(record: &Value) -> bool {
    matches!(record.get("automatic"), Some(Value::Bool(true)))
}

fn hero_of(game: &Game, record: &Value) -> Option<u8> {
    let id = record.get("hero")?.as_str()?;
    game.heroes.iter().position(|g| g.id == id).map(|h| h as u8)
}

fn card_name(game: &Game, card: u16) -> String {
    game.cards[card as usize].id.clone()
}

fn describe(game: &Game, note: &Note) -> String {
    let hero = |h: u8| game.heroes[h as usize].id.clone();
    match note {
        Note::Aimless {
            hero: h,
            card,
            round,
            turn,
            better,
        } => {
            let color = game.cards[*card as usize].color.map_or("?", |c| c.name());
            let better = if better.is_empty() {
                "nothing better in the hand".to_string()
            } else {
                better
                    .iter()
                    .map(|(c, why)| match why {
                        Better::Moves(n) => format!("{} (moves {n})", card_name(game, *c)),
                        Better::Skill => format!("{} (skill)", card_name(game, *c)),
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            format!(
                "  R{round}T{turn} {} committed {} ({color}) with nothing to hit; better: {better}",
                hero(*h),
                card_name(game, *card)
            )
        }
        Note::PlainMove {
            hero: h,
            card,
            round,
            turn,
        } => format!(
            "  R{round}T{turn} {} P: {} spent on a plain move",
            hero(*h),
            card_name(game, *card)
        ),
        Note::IdleSkill {
            hero: h,
            card,
            round,
            turn,
            offered,
        } => format!(
            "  R{round}T{turn} {} S: the skill of {} changes nothing{}",
            hero(*h),
            card_name(game, *card),
            if *offered {
                ""
            } else {
                " (the filter no longer offers it)"
            }
        ),
    }
}

/// The counts, and of the S how many the current offer filter would have kept the bot from (the
/// recorded game was played with an older filter: its bot picked a skill the menu no longer offers).
fn totals(b: &Behaviour, hidden: u64) -> String {
    let mut out = format!(
        "P {} S {} (not offered by the filter now: {hidden}); R1 bands {}/{} over {} teams; J {} turns in a pocket; attack cards by turn:",
        b.aimless_moves, b.idle_skills, b.bands, b.bands_possible, b.band_teams, b.pocket_turns
    );
    for t in 0..TURNS {
        out += &format!(" T{} {}/{}", t + 1, b.attack_commits[t], b.commits[t]);
    }
    out
}

/// Redoes one game and prints what the detectors flag at the bots' decisions. Returns the counts and
/// how many of the S the filter no longer offers.
fn game(path: &str, text: &str) -> Result<(Behaviour, u64), String> {
    let heroes = heroes().map_err(|e| e.to_string())?;
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().ok_or("empty replay")?;
    let setup = replay::Setup::parse(first).map_err(|e| e.to_string())?;
    let records: Vec<Value> = lines
        .map(|l| serde_json::from_str(l).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    let humans: Vec<&str> = records
        .iter()
        .filter(|r| r.get("type").and_then(Value::as_str) == Some("input") && !is_automatic(r))
        .filter_map(|r| r.get("hero")?.as_str())
        .collect();
    let board = Board::builtin(&setup.map).map_err(|e| e.to_string())?;
    let seats = replay::BotSeats {
        tracks_reveals: true,
        offer_filter: u16::MAX,
        human_offer_filter: 0,
    };
    let mut r =
        replay::build_tracking(&setup, board, &heroes, GameOptions { undo: true }, 0, seats)
            .map_err(|e| e.to_string())?;
    let bots: Vec<bool> = r
        .game
        .heroes
        .iter()
        .map(|g| !humans.contains(&g.id.as_str()))
        .collect();
    let names: Vec<&str> = r
        .game
        .heroes
        .iter()
        .zip(&bots)
        .filter(|(_, bot)| **bot)
        .map(|(g, _)| g.id.as_str())
        .collect();
    println!("{path}: bots {}", names.join(", "));
    let mut tracker = Tracker::only(&r.game, &r.st, bots.clone()).with_notes();
    let decisions: Vec<&Value> = records.iter().filter(|x| replay::is_decision(x)).collect();
    let owned: Vec<Value> = decisions.iter().map(|x| (*x).clone()).collect();
    let order = replay::effective_indices(&owned, owned.len()).map_err(|e| e.to_string())?;
    let flanks = Flanks::new(&r.game);
    let mut round_one_told = false;
    let mut shown = 0;
    for record in order.iter().map(|&i| decisions[i]) {
        tracker.observe(&r.game, &r.st);
        if !round_one_told && r.st.round >= 2 {
            round_one_told = true;
            println!("{}", end_of_round_one(&r.game, &r.st, &flanks, &bots));
        }
        if let Some(h) = hero_of(&r.game, record).filter(|&h| bots[h as usize])
            && let Some(mv) = to_move(&r.game, &r.st, record, h)
        {
            tracker.decision(&r.game, &r.st, &mv);
        }
        for note in tracker.notes.iter().flatten().skip(shown) {
            println!("{}", describe(&r.game, note));
        }
        shown = tracker.notes.as_ref().map_or(0, Vec::len);
        if let Err(e) = replay::apply(&mut r, record) {
            println!("  stopped: {e}");
            break;
        }
    }
    let mut counts = Behaviour::default();
    tracker.sides.iter().for_each(|s| counts.merge(s));
    counts.games = 1;
    let hidden = tracker
        .notes
        .iter()
        .flatten()
        .filter(|n| matches!(n, Note::IdleSkill { offered: false, .. }))
        .count() as u64;
    println!("  {}", totals(&counts, hidden));
    Ok((counts, hidden))
}

/// R1: where each team's heroes stood at the end of round 1: for each hero the band it was in (A, B
/// or C across the lane, in lower case when it was outside the battle zone), `*` marking a bot, and
/// how many bands the team covers.
fn end_of_round_one(game: &Game, st: &State, flanks: &Flanks, bots: &[bool]) -> String {
    let mut out = Vec::new();
    for team in [Team::Red, Team::Blue] {
        let mut stands = Vec::new();
        for (h, g) in game
            .heroes
            .iter()
            .enumerate()
            .filter(|(_, g)| g.team == team)
        {
            let tag = match hero_positions(game, st, h as u8).first() {
                None => "off the board".to_string(),
                Some(&tile) => {
                    let letter = flanks.band(tile).map_or('?', |b| char::from(b'A' + b));
                    let letter = if flanks.in_opening_fight(game, tile) {
                        letter
                    } else {
                        letter.to_ascii_lowercase()
                    };
                    let pocket = if flanks.is_pocket(tile) {
                        " (pocket)"
                    } else {
                        ""
                    };
                    format!("{letter}{pocket}")
                }
            };
            let bot = if bots[h] { "*" } else { "" };
            stands.push(format!("{}{bot} {tag}", g.id));
        }
        out.push(format!(
            "  end of R1, {team:?}: {} -> {} bands",
            stands.join(", "),
            flanks.covered(game, st, team)
        ));
    }
    out.join("\n")
}

/// The decision a record is, as the detectors see it: a card committed or a choice of action.
fn to_move(game: &Game, st: &State, record: &Value, hero: u8) -> Option<Move> {
    match record.get("type").and_then(Value::as_str)? {
        "commit" => {
            let id = record.get("card")?.as_str()?;
            let card = st.heroes[hero as usize]
                .hand
                .iter()
                .copied()
                .find(|c| game.cards[*c as usize].id == id)?;
            Some(Move::Plan {
                hero,
                plan: Plan::Commit(card),
            })
        }
        "input" => {
            let kind = st.request.as_ref()?.kind;
            let sel = selection_from_json(game, st, hero, record.get("sel")?)?;
            Some(Move::Input {
                hero,
                kind,
                answer: Answer::Sel(sel),
            })
        }
        _ => None,
    }
}

fn main() {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        eprintln!("usage: blunders <replay.jsonl[.gz]>...");
        std::process::exit(2);
    }
    let mut all = Behaviour::default();
    let mut hidden = 0;
    for path in &paths {
        match read(path).and_then(|text| game(path, &text)) {
            Ok((counts, h)) => {
                all.merge(&counts);
                hidden += h;
            }
            Err(e) => eprintln!("{path}: {e}"),
        }
    }
    println!("{} games: {}", all.games, totals(&all, hidden));
}
