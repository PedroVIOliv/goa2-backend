//! Bot B3, free mode: Rust's rule of thumb plays the 16 games **from the seed alone**
//! (`tests/fixtures/bot/regra-de-bolso.jsonl.gz`, recorded by
//! `tools/conferencia/bot/gravar_regra_de_bolso.py`) and the list of moves comes out equal to Python's,
//! move by move, to the recorded end (the round cutoff or the victory).
//!
//! It is B3's done criterion: nothing that Python recorded guides the game (neither an answer nor the
//! generator's position). It proves together the planning, the answers to all the requests, the rehearsals, the
//! upgrade and the order of draws (each generator spends the same 32-bit words as Python).

mod support;

use goa2::domain::board::Team;
use goa2::domain::state::{Game, State};
use goa2_bot::moves::moves_json;
use goa2_bot::{
    Agent, Answer, Ask, Config, Limits, Move, MoveLog, Plan, Reason, Style, Thumb, Winner, play,
};
use serde_json::Value;
use support::{first_difference, heroes, lines, meta, start};

/// The rule of thumb with what the Python generator adds to the upgrade move: the rehearsal
/// scores, in the order of the cards offered to the hero (`_record_upgrade`: `moves[-1].append(q)`). A drawn
/// upgrade (without a rehearsal) has no scores.
struct Recording<'a> {
    thumb: &'a mut Thumb,
    /// One entry per upgrade answered, in order.
    upgrades: Vec<Option<Vec<f64>>>,
}

impl Agent for Recording<'_> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.thumb.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let answer = self.thumb.answer(game, st, ask)?;
        if let Answer::Upgrade { hero, .. } = answer {
            let scored = self
                .thumb
                .upgrade_scores()
                .filter(|s| s.0 == hero)
                .map(|s| s.1.iter().map(|(_, q)| *q).collect());
            self.upgrades.push(scored);
        }
        Some(answer)
    }

    fn wants_numbers(&self) -> bool {
        self.thumb.wants_numbers()
    }
}

/// The `meta.json` list of moves, with the scores of each rehearsed upgrade at the end of the move.
fn recorded_moves(game: &Game, st: &State, moves: &[Move], upgrades: &[Option<Vec<f64>>]) -> Value {
    let mut upgrades = upgrades.iter();
    let mut out = moves_json(game, st, moves);
    for (json, mv) in out.as_array_mut().expect("list").iter_mut().zip(moves) {
        let is_upgrade = matches!(
            mv,
            Move::Input {
                answer: Answer::Upgrade { .. },
                ..
            }
        );
        if is_upgrade && let Some(Some(q)) = upgrades.next() {
            json.as_array_mut()
                .expect("move")
                .push(serde_json::json!(q));
        }
    }
    out
}

#[test]
fn rule_of_thumb_games_from_the_seed_alone_equal_the_python_ones() {
    let heroes = heroes();
    let recorded = lines("regra-de-bolso.jsonl.gz");
    assert_eq!(recorded.len() - 1, 16, "the 16 rule-of-thumb games");
    let mut moves_total = 0;
    let mut finished = 0;
    for rec in &recorded[1..] {
        let name = rec["name"].as_str().expect("name");
        let (game, mut st, seed) = start(&heroes, rec);
        let mut thumb = Thumb::new(&game, seed, Config::production()).with_style(Style::legacy());
        let mut log = MoveLog::default();
        let limits = Limits {
            max_rounds: Some(rec["max_rounds"].as_u64().expect("rounds") as u16),
            ..Limits::default()
        };
        let mut agent = Recording {
            thumb: &mut thumb,
            upgrades: Vec::new(),
        };
        let outcome = play(&game, &mut st, &mut agent, limits, &mut log)
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        let upgrades = agent.upgrades;

        let mine = recorded_moves(&game, &st, &log.0, &upgrades);
        let mine = mine.as_array().expect("list");
        let theirs = meta(rec["dir"].as_str().expect("folder"));
        let theirs = theirs["moves"].as_array().expect("moves");
        if let Some(diff) = first_difference(mine, theirs) {
            panic!("{name}: {diff}");
        }
        assert_eq!(
            mine.len() as u64,
            rec["decisions"].as_array().expect("decisions").len() as u64,
            "{name}"
        );

        // How the game ended: at the round cutoff, with no winner, or at the recorded victory.
        let winner = match outcome.winner {
            Some(Winner::Team(Team::Red)) => Value::from("RED"),
            Some(Winner::Team(Team::Blue)) => Value::from("BLUE"),
            Some(Winner::Hero(h)) => Value::from(game.heroes[h as usize].id.clone()),
            None => Value::Null,
        };
        assert_eq!(winner, rec["winner"], "{name}: winner");
        assert_eq!(
            u64::from(outcome.rounds),
            rec["rounds"].as_u64().expect("r"),
            "{name}: rounds"
        );
        let expected = if rec["winner"].is_null() {
            Reason::MaxRounds
        } else {
            Reason::GameOver
        };
        assert_eq!(outcome.reason, expected, "{name}: how it ended");
        finished += usize::from(outcome.reason == Reason::GameOver);

        // The same order of draws: each hero spent the same words of the generator.
        let words: Vec<u64> = (0..game.heroes.len() as u8)
            .map(|h| thumb.words_drawn(h))
            .collect();
        let recorded_words: Vec<u64> = rec["agents"]
            .as_array()
            .expect("agents")
            .iter()
            .map(|a| a["words"].as_u64().expect("words"))
            .collect();
        assert_eq!(words, recorded_words, "{name}: draw words per hero");
        moves_total += mine.len();
    }
    eprintln!(
        "16 rule-of-thumb games equal to Python's, {moves_total} moves, {finished} to the victory"
    );
    assert!(finished >= 2);
}
