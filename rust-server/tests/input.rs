//! Entrada de jogador que o motor não consegue interpretar vira `Err`, com o estado igual; a
//! resposta do tipo certo fora das opções continua aceita (ticket 10).

use goa2::domain::board::Board;
use goa2::domain::state::{GameType, Phase, create_game};
use goa2::engine::phases::{commit_card, pass_turn};
use goa2::engine::{Choice, ReqKind, Sel, process_stack, submit_input};
use goa2::error::InputError;

#[test]
fn bad_input_is_an_error_and_changes_nothing() {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) =
        create_game(board, &heroes, &["Arien"], &["Brogan"], GameType::Long, 1).unwrap();
    let before = format!("{st:?}");

    // Planejamento.
    assert_eq!(
        submit_input(&mut st, Sel::Int(0)),
        Err(InputError::NoPendingRequest)
    );
    let foreign = st.heroes[1].hand[0];
    assert_eq!(
        commit_card(&game, &mut st, 0, foreign),
        Err(InputError::CardNotInHand {
            hero: 0,
            card: foreign
        })
    );
    assert_eq!(
        pass_turn(&game, &mut st, 0),
        Err(InputError::HandNotEmpty { hero: 0 })
    );
    assert_eq!(
        commit_card(&game, &mut st, 9, foreign),
        Err(InputError::UnknownHero(9))
    );
    assert_eq!(format!("{st:?}"), before);
    let card = st.heroes[0].hand[0];
    commit_card(&game, &mut st, 0, card).unwrap();
    let second = st.heroes[0].hand[0];
    assert_eq!(
        commit_card(&game, &mut st, 0, second),
        Err(InputError::AlreadyCommitted(0))
    );
    commit_card(&game, &mut st, 1, foreign).unwrap();
    process_stack(&game, &mut st);
    assert_eq!(
        commit_card(&game, &mut st, 0, card),
        Err(InputError::NotPlanning(Phase::Resolution))
    );

    // O menu de ação: lê ação (e "CONFIRM"), não lê casa nem carta.
    let request = st.request.clone().unwrap();
    assert_eq!(request.kind, ReqKind::ChooseAction);
    let before = format!("{st:?}");
    for answer in [Sel::Card(card), Sel::Entity(0), Sel::Int(1)] {
        assert_eq!(
            submit_input(&mut st, answer),
            Err(InputError::WrongKind {
                request: ReqKind::ChooseAction,
                answer
            })
        );
    }
    assert_eq!(format!("{st:?}"), before);

    // Do tipo certo, fora das opções: aceita, e o passo pede de novo.
    assert!(!request.offers(&Sel::Choice(Choice::Yes)));
    submit_input(&mut st, Sel::Choice(Choice::Yes)).unwrap();
    process_stack(&game, &mut st);
    assert_eq!(st.request.unwrap().kind, ReqKind::ChooseAction);
}

/// Só o herói com a conferência completa pode ser oferecido para jogar.
#[test]
fn only_checked_heroes_are_ready() {
    let heroes = goa2::data::heroes().unwrap();
    let ready: Vec<&str> = heroes
        .iter()
        .filter(|h| goa2::effects::hero_is_ready(h).unwrap())
        .map(|h| h.name.as_str())
        .collect();
    assert_eq!(
        ready,
        [
            "Arien",
            "Bain",
            "Brogan",
            "Brynn",
            "Cutter",
            "Dodger",
            "Emmitt",
            "Garrus",
            "Gydion",
            "Hanu",
            "Ignatia",
            "Min",
            "Misa",
            "Mortimer",
            "Mrak",
            "NebKher",
            "Razzle",
            "Rowenna",
            "Sabina",
            "Silverarrow",
            "Snorri",
            "Swift",
            "Takahide",
            "Tali",
            "Tigerclaw",
            "Trinkets",
            "Ursafar",
            "Wasp",
            "Whisper",
            "Widget",
            "Wuk",
            "Xargatha"
        ]
    );
}
