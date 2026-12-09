//! B3 do bot, modo solto: a regra de bolso do Rust joga as 12 partidas **só a partir da semente**
//! (`tests/fixtures/bot/regra-de-bolso.jsonl.gz`, gravado por
//! `tools/conferencia/bot/gravar_regra_de_bolso.py`) e a lista de lances sai igual à do Python,
//! lance a lance, até o fim gravado (o corte de rodadas ou a vitória).
//!
//! É o critério de pronto do B3: nada do que o Python gravou guia a partida (nem resposta, nem
//! posição do gerador). Prova junto o planejamento, as respostas a todos os pedidos, os ensaios, o
//! upgrade e a ordem dos sorteios (cada gerador gasta as mesmas palavras de 32 bits do Python).

mod support;

use goa2::domain::board::Team;
use goa2::domain::state::{Game, State};
use goa2_bot::moves::moves_json;
use goa2_bot::{
    Agent, Answer, Ask, Config, Limits, Move, MoveLog, Plan, Reason, Thumb, Winner, play,
};
use serde_json::Value;
use support::{first_difference, heroes, lines, meta, start};

/// A regra de bolso com o que o gerador do Python acrescenta ao lance do upgrade: as notas do
/// ensaio, na ordem das cartas oferecidas ao herói (`_record_upgrade`: `moves[-1].append(q)`). Um
/// upgrade sorteado (sem ensaio) fica sem notas.
struct Recording<'a> {
    thumb: &'a mut Thumb,
    /// Uma entrada por upgrade respondido, na ordem.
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

/// A lista de lances do `meta.json`, com as notas de cada upgrade ensaiado no fim do lance.
fn recorded_moves(game: &Game, st: &State, moves: &[Move], upgrades: &[Option<Vec<f64>>]) -> Value {
    let mut upgrades = upgrades.iter();
    let mut out = moves_json(game, st, moves);
    for (json, mv) in out.as_array_mut().expect("lista").iter_mut().zip(moves) {
        let is_upgrade = matches!(
            mv,
            Move::Input {
                answer: Answer::Upgrade { .. },
                ..
            }
        );
        if is_upgrade && let Some(Some(q)) = upgrades.next() {
            json.as_array_mut()
                .expect("lance")
                .push(serde_json::json!(q));
        }
    }
    out
}

#[test]
fn rule_of_thumb_games_from_the_seed_alone_equal_the_python_ones() {
    let heroes = heroes();
    let recorded = lines("regra-de-bolso.jsonl.gz");
    assert_eq!(recorded.len() - 1, 12, "as 12 partidas da regra de bolso");
    let mut moves_total = 0;
    let mut finished = 0;
    for rec in &recorded[1..] {
        let name = rec["name"].as_str().expect("nome");
        let (game, mut st, seed) = start(&heroes, rec);
        let mut thumb = Thumb::new(&game, seed, Config::production());
        let mut log = MoveLog::default();
        let limits = Limits {
            max_rounds: Some(rec["max_rounds"].as_u64().expect("rodadas") as u16),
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
        let mine = mine.as_array().expect("lista");
        let theirs = meta(rec["dir"].as_str().expect("pasta"));
        let theirs = theirs["moves"].as_array().expect("lances");
        if let Some(diff) = first_difference(mine, theirs) {
            panic!("{name}: {diff}");
        }
        assert_eq!(
            mine.len() as u64,
            rec["decisions"].as_array().expect("decisões").len() as u64,
            "{name}"
        );

        // Como a partida acabou: no corte de rodadas, sem vencedor, ou na vitória gravada.
        let winner = match outcome.winner {
            Some(Winner::Team(Team::Red)) => Value::from("RED"),
            Some(Winner::Team(Team::Blue)) => Value::from("BLUE"),
            Some(Winner::Hero(h)) => Value::from(game.heroes[h as usize].id.clone()),
            None => Value::Null,
        };
        assert_eq!(winner, rec["winner"], "{name}: vencedor");
        assert_eq!(
            u64::from(outcome.rounds),
            rec["rounds"].as_u64().expect("r"),
            "{name}: rodadas"
        );
        let expected = if rec["winner"].is_null() {
            Reason::MaxRounds
        } else {
            Reason::GameOver
        };
        assert_eq!(outcome.reason, expected, "{name}: como acabou");
        finished += usize::from(outcome.reason == Reason::GameOver);

        // A mesma ordem de sorteios: cada herói gastou as mesmas palavras do gerador.
        let words: Vec<u64> = (0..game.heroes.len() as u8)
            .map(|h| thumb.words_drawn(h))
            .collect();
        let recorded_words: Vec<u64> = rec["agents"]
            .as_array()
            .expect("agentes")
            .iter()
            .map(|a| a["words"].as_u64().expect("palavras"))
            .collect();
        assert_eq!(
            words, recorded_words,
            "{name}: palavras de sorteio por herói"
        );
        moves_total += mine.len();
    }
    eprintln!(
        "12 partidas da regra de bolso iguais ao Python, {moves_total} lances, {finished} até a vitória"
    );
    assert!(finished >= 2);
}
