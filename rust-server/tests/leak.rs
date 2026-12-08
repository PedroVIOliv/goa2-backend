//! Vazamento: nas partidas aleatórias, nenhuma mensagem para um destinatário contém, em texto
//! nenhum, o id ou o nome de uma carta escondida dele.
//!
//! Não usa o Python: o que é "escondido de X" sai do estado da partida, por uma regra escrita aqui
//! de novo (não é a de `visibility::card_visible_to`, que o teste confere). Uma carta de OUTRO
//! herói é escondida de X, a menos que esteja virada para cima num lugar público (jogada, descarte,
//! a carta do turno, a ultimate ou um feitiço já lançado). Carta virada para baixo é escondida de
//! todos, menos do dono, que a vê na lista do baralho dele (a visão do Python mostra o `deck`
//! inteiro ao dono).
//!
//! A cada decisão confere a mensagem de cada herói e do espectador (`view`, o pedido que ele pode
//! ver, `awaiting_input` e os eventos desde a decisão anterior, já filtrados): os textos dos valores
//! são juntados e procurados por cada id e nome de carta escondida, e as chaves comparadas por
//! inteiro (`time_control` não é a carta `control`). Um id ou nome que só aparece como pedaço do
//! texto de outra carta (`melee` em "Defeat an enemy melee minion", `threaten` em
//! `threatening_slash`) não conta. O tabuleiro, igual para todos, é conferido à parte contra TODAS
//! as cartas, só quando muda. Os eventos são medidos contra o estado no envio, como no servidor:
//! uma carta virada para baixo quando o evento nasceu, e já revelada ao enviar, é pública.
//!
//! `LEAK_GAMES=200` muda o número de partidas (o padrão é 12) e `HEROES=Arien,Brogan` limita os
//! heróis.

use goa2::data::{CardState, HeroDef};
use goa2::domain::board::Board;
use goa2::domain::state::{CardId, Game, GameType, Phase, State, create_game};
use goa2::domain::view::{self, Viewer};
use goa2::domain::visibility;
use goa2::domain::wire::{Events, event_json, request_json};
use goa2::engine::phases::{
    commit_card, finish_planning, pass_turn, planning_open_for_second_card,
};
use goa2::engine::{Choice, Player, Sel, process_stack, submit_input};
use serde_json::{Map, Value, json};
use std::collections::HashSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Mutex;

/// xorshift64*: basta para escolher opções; sem dependência.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 33) as usize % n
    }
}

/// Uma decisão aleatória (a mesma de `tests/random_games.rs`).
fn decide(game: &Game, st: &mut State, rng: &mut Rng) {
    if st.phase == Phase::Planning {
        // Quem falta confirmar a carta, ou quem joga duas (Emmitt) e ainda pode a segunda.
        let hero = (0..st.heroes.len() as u8)
            .find(|h| {
                !st.pending_inputs.iter().any(|(p, _)| p == h)
                    || planning_open_for_second_card(game, st, *h)
            })
            .expect("planejamento sem herói por jogar");
        let hand = st.heroes[hero as usize].hand.clone();
        let second = st.pending_inputs.iter().any(|(p, _)| *p == hero);
        if second && rng.below(3) == 0 {
            finish_planning(game, st, hero).unwrap();
        } else if hand.is_empty() {
            pass_turn(game, st, hero).unwrap();
        } else {
            commit_card(game, st, hero, hand[rng.below(hand.len())]).unwrap();
        }
        if st.phase == Phase::Planning {
            return;
        }
    } else {
        let req = st.request.as_ref().expect("sem pedido");
        let n = req.options.len() + req.can_skip as usize;
        assert!(n > 0, "pedido sem opção: {req:?}");
        let answer = match req.options.get(rng.below(n)) {
            Some(option) => *option,
            None => Sel::Choice(Choice::Skip),
        };
        submit_input(st, answer).unwrap();
    }
    process_stack(game, st);
}

/// As cartas de OUTROS heróis que `me` (`None`: o espectador) não pode ver. A regra, de novo:
/// uma carta de outro herói só aparece virada para cima num lugar público.
fn hidden_from(game: &Game, st: &State, me: Option<u8>) -> Vec<CardId> {
    let mut hidden = Vec::new();
    // O palpite do Bain vira uma carta da mão da vítima para cima, de propósito, para a mesa toda
    // (`GUESSED_CARD_REVEALED` e `card_guess` na visão): no Python é uma exceção de nome, e
    // continua pública enquanto o palpite está na mesa.
    let guessed: Vec<CardId> = st.card_guess.as_ref().map_or_else(Vec::new, |g| {
        g.attempts
            .iter()
            .filter(|a| a.correct.is_some())
            .map(|a| a.card)
            .collect()
    });
    for (o, hero) in game.heroes.iter().enumerate() {
        if me == Some(o as u8) {
            continue;
        }
        let hs = &st.heroes[o];
        let cards = hero
            .deck
            .clone()
            .chain(hero.ultimate)
            .chain(hero.spells.clone());
        for c in cards {
            let inst = &st.cards[c as usize];
            let public_place = hs.played.contains(&Some(c))
                || hs.discard.contains(&c)
                || hs.current == Some(c)
                || hs.extra == Some(c)
                || hero.ultimate == Some(c)
                || (hero.spells.contains(&c) && inst.state == CardState::OutsideSpellbook);
            // Na mão, no baralho e no livro de feitiços nunca; virada para baixo, nunca.
            let in_hand = hs.hand.contains(&c);
            if guessed.contains(&c) {
                continue;
            }
            if in_hand || !public_place || inst.facedown {
                hidden.push(c);
            }
        }
    }
    hidden
}

/// Todo texto de `v`: os valores, juntados por NUL em `out`, e as chaves, em `keys`.
fn texts<'a>(v: &'a Value, out: &mut String, keys: &mut HashSet<&'a str>) {
    match v {
        Value::String(s) => {
            out.push_str(s);
            out.push('\0');
        }
        Value::Array(a) => a.iter().for_each(|x| texts(x, out, keys)),
        Value::Object(m) => {
            for (k, x) in m {
                keys.insert(k);
                texts(x, out, keys);
            }
        }
        _ => {}
    }
}

/// Um texto que identifica uma carta (o id ou o nome). Alguns são parte de outros, de cartas que
/// podem aparecer (`threaten` em `threatening_slash`, o nome `Shield` em `Shield Bash`): achar o
/// menor dentro do maior não é vazamento, então cada um leva a lista dos textos maiores que o
/// contêm e a posição dele dentro de cada um.
struct Needle {
    text: String,
    card: String,
    inside: Vec<(String, usize)>,
}

/// Textos públicos que trazem o id de uma carta como palavra comum: "melee" nos pedidos do Gydion
/// (Disintegrate) e da Xargatha (Control, Constrict e Final Embrace), e "control" no tipo de efeito
/// `control_next_action` e no `effect` `action_control` do Hanu. O texto é público; ele não mostra
/// a carta `melee` nem a `control`.
const PUBLIC_TEXTS_WITH_CARD_WORDS: &[&str] = &[
    "Remove an adjacent token or enemy melee/ranged minion",
    "Select an enemy ranged or melee minion in radius (or skip to select after movement instead)",
    "Select an enemy ranged or melee minion in radius",
    "Select enemy melee minion to defeat (Constrict)",
    "Select enemy melee or ranged minion to defeat (Final Embrace)",
    "control_next_action",
    "action_control",
];

/// Os dois `Needle` (id e nome) de cada carta do jogo, na ordem de `game.cards`.
fn needle_table(game: &Game) -> Vec<[Needle; 2]> {
    // Os textos de cartas que podem trazer um id ou nome como pedaço: ids, nomes e o texto
    // impresso (`melee` em "Defeat an enemy melee minion").
    let strings: Vec<&str> = game
        .cards
        .iter()
        .flat_map(|c| {
            let text = goa2::data::card_print(&c.id).and_then(|p| p.effect_text.as_deref());
            [Some(c.id.as_str()), Some(c.name.as_str()), text]
        })
        .flatten()
        .chain(PUBLIC_TEXTS_WITH_CARD_WORDS.iter().copied())
        .collect();
    let make = |text: &str, card: &str| Needle {
        text: text.to_string(),
        card: card.to_string(),
        inside: strings
            .iter()
            .filter(|k| k.len() > text.len())
            .flat_map(|k| k.match_indices(text).map(|(at, _)| (k.to_string(), at)))
            .collect(),
    };
    game.cards
        .iter()
        .map(|c| [make(&c.id, &c.id), make(&c.name, &c.id)])
        .collect()
}

/// O primeiro dos `needles` que aparece nos valores `text` fora de um texto maior que o contém,
/// com o trecho em volta, ou nas chaves `keys` por inteiro.
fn find_leak(text: &str, keys: &HashSet<&str>, needles: &[&Needle]) -> Option<String> {
    for n in needles {
        // Chave: só vale o texto inteiro (`time_control` não é a carta `control`).
        if keys.contains(n.text.as_str()) {
            return Some(format!("tem a chave {:?} (carta {})", n.text, n.card));
        }
        for (at, _) in text.match_indices(n.text.as_str()) {
            let within = n.inside.iter().any(|(big, off)| {
                at >= *off && text.as_bytes()[at - off..].starts_with(big.as_bytes())
            });
            if within {
                continue;
            }
            let around: String = text[at.saturating_sub(60)..]
                .chars()
                .take(160)
                .collect::<String>()
                .replace('\0', " | ");
            return Some(format!(
                "contém {:?} (carta {}): ...{around}...",
                n.text, n.card
            ));
        }
    }
    None
}

/// Os `Needle` das cartas `cards`.
///
/// O tipo de uma ficha (`smoke_bomb`) pode ser também o id de uma carta (a Smoke Bomb da Min) e
/// está no tabuleiro e nos eventos de ficha: esse texto é a ficha, então o id da carta fica fora
/// da busca (o nome dela, "Smoke Bomb", continua nela).
fn needles(table: &[[Needle; 2]], cards: impl IntoIterator<Item = CardId>) -> Vec<&Needle> {
    cards
        .into_iter()
        .flat_map(|c| table[c as usize].iter())
        .filter(|n| {
            !goa2::domain::state::TOKEN_SUPPLY
                .iter()
                .any(|(_, _, name)| *name == n.text)
        })
        .collect()
}

/// O que o tabuleiro da visão tem de diferente de uma decisão para outra (ver `tests/trace.rs`).
type BoardKey = (
    Vec<Option<goa2::domain::state::EntityId>>,
    Vec<goa2::domain::state::EntityId>,
);

/// As partes da visão com o tabuleiro de fora: ele é igual para todos e quase nunca muda, então se
/// confere à parte (`check_board`).
struct NoBoard;

impl view::Pieces for NoBoard {
    fn board(&mut self, _: &Game, _: &State) -> Value {
        Value::Null
    }

    fn hero(&mut self, game: &Game, st: &State, h: u8, own: bool) -> Value {
        view::hero_view(game, st, h, own)
    }
}

/// Confere o tabuleiro contra TODAS as cartas (ele não pode ter carta nenhuma), só quando mudou.
fn check_board(
    game: &Game,
    st: &State,
    table: &[[Needle; 2]],
    last: &mut Option<BoardKey>,
) -> Result<(), String> {
    let key = (st.occupant.to_vec(), st.board_order());
    if last.as_ref() == Some(&key) {
        return Ok(());
    }
    let board = view::board(game, st);
    let (mut text, mut keys) = (String::new(), HashSet::new());
    texts(&board, &mut text, &mut keys);
    let all = needles(table, 0..game.cards.len() as CardId);
    if let Some(why) = find_leak(&text, &keys, &all) {
        return Err(format!("o tabuleiro {why}"));
    }
    *last = Some(key);
    Ok(())
}

/// Confere as mensagens de todos os destinatários neste estado; `events` são os eventos desde a
/// decisão anterior (o JSON de antes do filtro).
fn check(
    game: &Game,
    st: &State,
    events: &[Value],
    table: &[[Needle; 2]],
    last_board: &mut Option<BoardKey>,
) -> Result<(), String> {
    check_board(game, st, table, last_board)?;
    let request = st.request.as_ref().map(|r| request_json(game, st, r));
    let viewers = (0..game.heroes.len() as u8)
        .map(Viewer::Hero)
        .chain([Viewer::Spectator]);
    for viewer in viewers {
        let me = match viewer {
            Viewer::Hero(h) => Some(h),
            _ => None,
        };
        let mut msg = Map::new();
        msg.insert(
            "view".into(),
            view::build_with(game, st, viewer, &mut NoBoard),
        );
        if let Some(mine) = request
            .as_ref()
            .and_then(|r| visibility::request_for(game, st, r, viewer))
        {
            msg.insert("input_request".into(), mine);
        }
        msg.insert(
            "awaiting_input".into(),
            json!(visibility::awaiting(game, st)),
        );
        if !events.is_empty() {
            msg.insert(
                "events".into(),
                Value::Array(visibility::events_for(game, st, events, viewer)),
            );
        }
        let msg = Value::Object(msg);
        let (mut text, mut keys) = (String::new(), HashSet::new());
        texts(&msg, &mut text, &mut keys);
        let hidden_cards = hidden_from(game, st, me);
        // Os feitiços do livro que o pedido ao destinatário oferece: quem escolhe o feitiço a
        // lançar ou a tirar os vê, mesmo sendo de outro herói (a NebKher copiando uma carta do
        // Gydion; `_revealed_spell_options`). Só nesse pedido e só para quem responde.
        let offered: Vec<CardId> = match (&st.request, viewer) {
            (Some(r), Viewer::Hero(h)) if r.player == Player::Hero(h) => r
                .options
                .iter()
                .filter_map(|o| match o {
                    Sel::Card(c) if game.heroes.iter().any(|g| g.spells.contains(c)) => Some(*c),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let hidden_cards: Vec<CardId> = hidden_cards
            .into_iter()
            .filter(|c| !offered.contains(c))
            .collect();
        // Duas cartas de heróis diferentes podem ter o mesmo nome (a "High Ground" do Bain e a da
        // Brynn) ou o texto de um id e de um `effect_id` (o feitiço `shield` do Gydion e a
        // `brogan_shield`): o id ou o nome de uma escondida não vale se o destinatário vê outra
        // carta com esse texto como nome ou `effect_id`.
        let visible_names: HashSet<&str> = (0..game.cards.len() as CardId)
            .filter(|c| !hidden_cards.contains(c))
            .flat_map(|c| {
                let card = &game.cards[c as usize];
                [card.name.as_str(), card.effect_id.as_str()]
            })
            .collect();
        let hidden: Vec<&Needle> = needles(table, hidden_cards.iter().copied())
            .into_iter()
            .filter(|n| !visible_names.contains(n.text.as_str()))
            .collect();
        if let Some(why) = find_leak(&text, &keys, &hidden) {
            return Err(format!("a mensagem para {viewer:?} {why}"));
        }
    }
    Ok(())
}

/// Joga uma partida aleatória conferindo cada decisão.
fn play(
    heroes: &[HeroDef],
    red: &[&str],
    blue: &[&str],
    seed: u64,
) -> Result<(u32, usize), String> {
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) = create_game(board, heroes, red, blue, GameType::Quick, seed as u128)
        .map_err(|e| format!("criação: {e}"))?;
    st.events = Events::on();
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let (mut decisions, mut messages) = (0, 0);
    let mut failure = None;
    let mut last_board = None;
    let table = needle_table(&game);
    let outcome = catch_unwind(AssertUnwindSafe(|| {
        while st.phase != Phase::GameOver && failure.is_none() {
            assert!(decisions < 50_000, "partida sem fim");
            decide(&game, &mut st, &mut rng);
            decisions += 1;
            let events: Vec<Value> = st
                .take_events()
                .iter()
                .map(|e| event_json(&game, &st, e))
                .collect();
            if let Err(why) = check(&game, &st, &events, &table, &mut last_board) {
                failure = Some(format!("decisão {decisions}: {why}"));
            }
            messages += game.heroes.len() + 1;
        }
    }));
    if let Some(why) = failure {
        return Err(why);
    }
    outcome
        .map(|()| (decisions, messages))
        .map_err(|_| format!("pânico na decisão {decisions}"))
}

#[test]
fn no_message_carries_a_card_hidden_from_its_recipient() {
    let all = goa2::data::heroes().unwrap();
    let pool: Vec<&str> = match std::env::var("HEROES") {
        Ok(names) => names.split(',').map(|n| &*Box::leak(n.into())).collect(),
        Err(_) => all
            .iter()
            .filter(|h| goa2::effects::hero_is_ready(h).unwrap())
            .map(|h| h.name.as_str())
            .collect(),
    };
    assert!(pool.len() >= 3, "heróis demais faltando: {pool:?}");
    let games: usize = std::env::var("LEAK_GAMES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(12);
    // As mesas: metade em 1 contra 1, metade em 2 contra 2 (para o aliado também não ver a mão),
    // girando pelos heróis para que todos apareçam.
    let tables: Vec<(Vec<&str>, Vec<&str>)> = (0..games)
        .map(|i| {
            let pick = |k: usize| pool[(i * 3 + k * 7 + i / pool.len()) % pool.len()];
            let (a, b) = (pick(0), pick(1));
            let (c, d) = (pick(2), pick(3));
            let distinct = |xs: &[&str]| {
                xs.iter()
                    .all(|x| xs.iter().filter(|y| *y == x).count() == 1)
            };
            if i % 2 == 1 && distinct(&[a, b, c, d]) {
                (vec![a, c], vec![b, d])
            } else if distinct(&[a, b]) {
                (vec![a], vec![b])
            } else {
                (vec![a], vec![pool[(i + 1) % pool.len()]])
            }
        })
        .collect();
    std::panic::set_hook(Box::new(|_| {}));
    let workers = std::thread::available_parallelism().map_or(1, |n| n.get().min(8));
    let next = Mutex::new(0usize);
    let done = Mutex::new((0u64, 0usize, Vec::<String>::new()));
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    let i = {
                        let mut n = next.lock().unwrap();
                        *n += 1;
                        *n - 1
                    };
                    let Some((red, blue)) = tables.get(i) else {
                        break;
                    };
                    let result = play(&all, red, blue, i as u64 + 1);
                    let mut done = done.lock().unwrap();
                    match result {
                        Ok((decisions, messages)) => {
                            done.0 += decisions as u64;
                            done.1 += messages;
                        }
                        Err(why) => done
                            .2
                            .push(format!("{red:?} contra {blue:?}, semente {}: {why}", i + 1)),
                    }
                }
            });
        }
    });
    let _ = std::panic::take_hook();
    let (decisions, messages, failures) = done.into_inner().unwrap();
    println!("{games} partidas, {decisions} decisões, {messages} mensagens sem carta escondida");
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}
