//! M3 do bot: os números do pedido (`Request::context` e `Request::option_info`) têm chave própria,
//! separada da coleta de eventos.
//!
//! A mesma partida gravada é refeita com a chave desligada (o padrão, como o treino e a busca), só
//! com os números (`Events::numbers_only`, o que a regra de bolso usa) e com tudo ligado (o jogo ao
//! vivo). Desligada, o pedido nasce sem números; só com eles, nasce com os mesmos do jogo ao vivo e
//! ainda assim ninguém coleta evento; e as três partidas têm os mesmos lances.

mod support;

use goa2::domain::state::{Game, State};
use goa2::domain::wire::Events;
use goa2_bot::tape::Tape;
use goa2_bot::{Limits, Move, MoveLog, Observer, play};
use support::{heroes, lines, recorded, start};

/// Guarda, por decisão de pedido, o que o pedido trazia de números, e os lances.
#[derive(Default)]
struct Numbers {
    per_request: Vec<String>,
    moves: MoveLog,
}

impl Observer for Numbers {
    fn decision(&mut self, game: &Game, st: &State, mv: &Move) {
        if let Some(r) = st.request.as_ref() {
            self.per_request
                .push(format!("{:?} {:?}", r.context, r.option_info));
        }
        self.moves.decision(game, st, mv);
    }
}

fn run(events: Events) -> (Numbers, bool) {
    let heroes = heroes();
    let games = lines("regra-de-bolso.jsonl.gz");
    let rec = &games[1];
    let (game, mut st, _) = start(&heroes, rec);
    st.events = events;
    let mut tape = Tape::new(
        rec["decisions"]
            .as_array()
            .expect("decisões")
            .iter()
            .map(recorded)
            .collect(),
    );
    let mut seen = Numbers::default();
    let limits = Limits {
        max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    play(&game, &mut st, &mut tape, limits, &mut seen).expect("partida");
    assert!(tape.mismatches.is_empty(), "{}", tape.mismatches.join("\n"));
    // `take_events` só devolve algo a quem coleta.
    let collected = !st.take_events().is_empty();
    (seen, collected)
}

#[test]
fn numbers_have_their_own_switch() {
    let (off, off_events) = run(Events::default());
    let (only, only_events) = run(Events::numbers_only());
    let (live, live_events) = run(Events::on());

    // Desligada, nenhum pedido traz número; ninguém coleta evento.
    assert!(!off_events);
    assert!(
        off.per_request.iter().all(|r| r == "[] []"),
        "pedido com número com a chave desligada"
    );
    // Só com os números, o pedido traz os mesmos do jogo ao vivo e nenhum evento é coletado.
    assert!(!only_events, "a chave dos números coletou evento");
    assert!(live_events, "o jogo ao vivo deixou de coletar evento");
    assert!(
        only.per_request.iter().any(|r| r != "[] []"),
        "a partida não tem um pedido com número"
    );
    assert_eq!(only.per_request, live.per_request);
    assert_eq!(off.per_request.len(), only.per_request.len());
    // E as três jogam os mesmos lances.
    assert_eq!(off.moves.0, only.moves.0);
    assert_eq!(off.moves.0, live.moves.0);
}
