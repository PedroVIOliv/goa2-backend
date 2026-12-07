//! As peças da fundação que nenhuma partida gravada exercita ainda, testadas direto. Isto
//! confere o que o código faz contra a leitura do Python, não contra o Python rodando: a
//! conferência de verdade vem com as partidas dos heróis que usam cada peça.

use goa2::active::{
    ActiveEffect, AffectsFilter, DurationType, EffectScope, EffectType, Shape, create_effect,
};
use goa2::board::Board;
use goa2::combat::is_immune_to_actor;
use goa2::context::{Key, Val};
use goa2::data::Stat;
use goa2::engine::{Choice, ReqKind, Sel, UnitRef, process_stack, submit_input};
use goa2::filters::{Cand, Filter};
use goa2::state::{EntityId, Game, GameType, State, create_game};
use goa2::steps::Step;
use goa2::steps::selection::MultiSelect;
use goa2::steps::utility::{Comparison, CountStep, ForEach};

/// Uma partida nova com o primeiro herói do vermelho agindo.
fn game(red: &[&str], blue: &[&str]) -> (Game, State) {
    let heroes = goa2::data::heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) = create_game(board, &heroes, red, blue, GameType::Long, 1).unwrap();
    st.current_actor = Some(st.hero_entity(0));
    (game, st)
}

/// Põe a unidade numa casa vazia ao lado de `near`.
fn put_next_to(game: &Game, st: &mut State, unit: EntityId, near: EntityId) {
    let spot = game.board.neighbors[st.pos[near as usize].unwrap() as usize]
        .iter()
        .flatten()
        .copied()
        .find(|t| st.occupant[*t as usize].is_none() && !game.board.tile(*t).terrain)
        .unwrap();
    st.place(unit, spot);
}

fn run(game: &Game, st: &mut State, steps: Vec<Step>) {
    st.stack.extend(steps.into_iter().rev().map(Into::into));
    process_stack(game, st);
}

/// As auras de valor e de movimento saem da tabela exportada do Python, sem código no herói.
#[test]
fn auras_come_from_the_exported_table() {
    // Xargatha, Metamorphosis: +1 de movimento por inimigo adjacente, e atravessa obstáculos.
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let movement = |st: &State| goa2::rules::computed_stat(&g, st, me, Stat::Movement, 3);
    assert_eq!(movement(&st), 3, "a ultimate só vale no nível 8");
    st.heroes[0].level = 8;
    let alone = movement(&st);
    put_next_to(&g, &mut st, brogan, me);
    assert_eq!(movement(&st), alone + 1);
    let ultimate = g.heroes[0].ultimate.unwrap();
    assert!(g.effect(ultimate).unwrap().moves_through_obstacles);

    // Trinkets, Unlimited Firepower: +1 de alcance, fixo.
    let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
    let me = st.hero_entity(0);
    st.heroes[0].level = 8;
    assert_eq!(goa2::rules::computed_stat(&g, &st, me, Stat::Range, 2), 3);

    // Sabina, Big Sodding Gun: +2 de ataque, só com carta básica de ataque em jogo.
    let (g, mut st) = game(&["Sabina"], &["Brogan"]);
    let me = st.hero_entity(0);
    st.heroes[0].level = 8;
    let attack = |st: &State| goa2::rules::computed_stat(&g, st, me, Stat::Attack, 4);
    assert_eq!(attack(&st), 4, "sem carta do turno, a aura não vale");
    let basic = |c: &u16| goa2::rules::is_basic(&g, *c);
    let attacks = |c: &u16| g.cards[*c as usize].primary_action == Some(goa2::data::Action::Attack);
    let hand = st.heroes[0].hand.clone();
    st.heroes[0].current = hand.iter().copied().find(|c| basic(c) && attacks(c));
    assert_eq!(attack(&st), 6);
    st.heroes[0].current = hand.iter().copied().find(|c| !basic(c) && attacks(c));
    assert_eq!(attack(&st), 4, "carta de ataque que não é básica");
}

/// F10: as consultas de efeito ativo que as partidas gravadas não exercitam de modo visível.
/// (As da Misa criam o AREA_STAT_MODIFIER, mas ela não é atacada no mesmo turno: a conferência
/// passa mesmo com a consulta ignorando o valor.)
#[test]
fn active_effect_queries_without_a_game() {
    let (g, mut st) = game(&["Misa"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let effect = |effect_type: EffectType, stat_type: Option<Stat>| {
        let scope = EffectScope {
            shape: Shape::Point,
            range: 0,
            origin: Some(me),
            affects: AffectsFilter::SelfOnly,
        };
        ActiveEffect {
            source: me,
            stat_type,
            stat_value: 3,
            is_active: true,
            ..ActiveEffect::new(effect_type, scope, DurationType::ThisTurn)
        }
    };
    // AREA_STAT_MODIFIER (a defesa do Matter of Honor): +3 só para a Misa, só neste turno.
    let defense = |st: &State, unit| goa2::rules::computed_stat(&g, st, unit, Stat::Defense, 3);
    let boost = effect(EffectType::AreaStatModifier, Some(Stat::Defense));
    create_effect(&g, &mut st, boost);
    assert_eq!(defense(&st, me), 6);
    assert_eq!(defense(&st, brogan), 3);
    st.turn += 1;
    assert_eq!(defense(&st, me), 3, "o efeito é deste turno");
    st.turn -= 1;

    // DOUBLE_ITEMS: o bônus de item de quem criou o efeito vale em dobro.
    let attack = |st: &State| goa2::rules::computed_stat(&g, st, me, Stat::Attack, 2);
    st.heroes[0].items.push((Stat::Attack, 1));
    assert_eq!(attack(&st), 3);
    create_effect(&g, &mut st, effect(EffectType::DoubleItems, None));
    assert_eq!(attack(&st), 4);

    // IMMUNITY_ENEMY_ACTIONS: imune às ações de inimigos, não às próprias.
    assert!(!is_immune_to_actor(&g, &st, me, Some(brogan)));
    create_effect(&g, &mut st, effect(EffectType::ImmunityEnemyActions, None));
    assert!(is_immune_to_actor(&g, &st, me, Some(brogan)));
    assert!(!is_immune_to_actor(&g, &st, me, Some(me)));
}

/// `CountMatchFilter` com os sub-filtros do `charge_anchor_filter` do Python dá, em toda casa,
/// o mesmo que o `ChargeAnchor` (a versão direta, conferida pelas partidas do Brogan).
#[test]
fn count_match_agrees_with_the_charge_anchor() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    let general = Filter::count_match(
        vec![Filter::near_candidate(1), Filter::enemy(), Filter::Immunity],
        1,
    )
    .bind(&g, &st);
    let direct = Filter::ChargeAnchor.bind(&g, &st);
    let tiles = 0..g.board.tiles.len() as u16;
    let passing = tiles
        .filter(|t| {
            let (a, b) = (
                general.check(&g, &st, Cand::Tile(*t)),
                direct.check(&g, &st, Cand::Tile(*t)),
            );
            assert_eq!(a, b, "casa {t}");
            a
        })
        .count();
    assert!(passing > 0);
    // E conta: nenhuma casa tem 9 inimigos ao lado.
    let nine = Filter::count_match(vec![Filter::near_candidate(1), Filter::enemy()], 9);
    let nine = nine.bind(&g, &st);
    assert!((0..g.board.tiles.len() as u16).all(|t| !nine.check(&g, &st, Cand::Tile(t))));
}

/// `CountStep`, `CollectUnitsStep` e `ForEachStep`: conta, junta e percorre.
#[test]
fn count_collect_and_for_each() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let enemies = || vec![Filter::enemy()];
    run(
        &g,
        &mut st,
        vec![
            CountStep::units(enemies(), Key::DiscardCount).into(),
            CountStep::collect(enemies(), Key::ClearTargets),
            // Para cada inimigo, guarda-o numa segunda lista: a ordem tem de ser a mesma.
            ForEach::new(
                Key::ClearTargets,
                Key::VictimId,
                vec![
                    Step::RecordTarget {
                        input_key: Key::VictimId,
                        output_list_key: Key::DefeatLog,
                    }
                    .into(),
                ],
            )
            .into(),
        ],
    );
    let Some(Val::List(collected)) = st.ctx.get(Key::ClearTargets).cloned() else {
        panic!("sem lista")
    };
    assert!(collected.len() > 1, "Brogan e os lacaios dele");
    // Os padrões do Python diferem: o `CountStep` conta os imunes e o `CollectUnitsStep` os
    // tira. O imune aqui é o lacaio pesado, protegido enquanto há outro lacaio dele na zona.
    assert_eq!(
        st.ctx.get(Key::DiscardCount),
        Some(&Val::Int(collected.len() as i64 + 1))
    );
    assert_eq!(st.ctx.get(Key::DefeatLog), Some(&Val::List(collected)));
}

/// `MultiSelectStep`: um pedido por escolha, sem repetir quem já foi escolhido, e "DONE" fecha.
#[test]
fn multi_select_asks_until_done() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let select = MultiSelect::units("Pick ({}/{})", Key::ClearTargets, 3, vec![Filter::enemy()]);
    run(&g, &mut st, vec![select.into()]);
    let first = st.request.clone().unwrap();
    assert_eq!(first.kind, ReqKind::SelectUnit);
    assert!(first.can_skip, "o mínimo é 0: pode terminar antes");
    let pick = first.options[0];
    submit_input(&mut st, pick).unwrap();
    process_stack(&g, &mut st);
    let second = st.request.clone().unwrap();
    assert_eq!(second.options.len(), first.options.len() - 1);
    assert!(!second.options.contains(&pick));
    submit_input(&mut st, Sel::Choice(Choice::Done)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    let Sel::Entity(picked) = pick else { panic!() };
    assert_eq!(
        st.ctx.get(Key::ClearTargets),
        Some(&Val::List(vec![Val::Entity(picked)]))
    );
}

/// Os passos pequenos de contexto: distância, tipo, soma, combinação e a casa atrás do alvo.
#[test]
fn small_context_steps() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    run(
        &g,
        &mut st,
        vec![
            Step::CheckDistance {
                unit_a: UnitRef::Id(me),
                unit_b: UnitRef::Key(Key::VictimId),
                operator: Comparison::Le,
                threshold: 1,
                output_key: Key::CanRepeat,
            },
            Step::CheckUnitType {
                unit: UnitRef::Key(Key::VictimId),
                expected: goa2::filters::UnitKind::Hero,
                output_key: Key::TargetIsHero,
            },
            Step::CombineBooleanContext {
                key_a: Key::CanRepeat,
                key_b: Key::TargetIsHero,
                output_key: Key::HeroDied,
                and: true,
            },
            Step::AddContextValue {
                key: Key::DiscardCount,
                amount: 2,
            },
            Step::AddContextValue {
                key: Key::DiscardCount,
                amount: 3,
            },
            Step::ComputeHex {
                origin_key: None,
                target_key: Key::VictimId,
                scale: 1,
                output_key: Key::TargetHex,
            },
            // Sem ataque nesta chave, ninguém foi derrotado.
            Step::CheckTargetDefeated {
                target_key: Key::VictimId1,
                output_key: Key::HasDiscard,
                by_actor: false,
            },
        ],
    );
    assert_eq!(st.ctx.get(Key::CanRepeat), Some(&Val::Bool(true)));
    assert_eq!(st.ctx.get(Key::TargetIsHero), Some(&Val::Bool(true)));
    assert_eq!(st.ctx.get(Key::HeroDied), Some(&Val::Bool(true)));
    assert_eq!(st.ctx.get(Key::DiscardCount), Some(&Val::Int(5)));
    assert_eq!(st.ctx.get(Key::HasDiscard), Some(&Val::Bool(false)));
    // A casa calculada fica em linha com os dois, a 2 de quem age.
    let hex = |e: EntityId| g.board.tile(st.pos[e as usize].unwrap()).hex;
    let Some(Val::Hex(behind)) = st.ctx.get(Key::TargetHex) else {
        panic!("sem casa")
    };
    assert_eq!(hex(me).distance(*behind), 2);
    assert_eq!(hex(brogan).distance(*behind), 1);
}

/// Sabina, Big Sodding Gun (nível 8): empurrar um herói inimigo o faz descartar ou ser derrotado.
/// Empurrar lacaio, ou herói aliado, não faz nada; abaixo do nível 8, também não.
#[test]
fn big_sodding_gun_punishes_a_pushed_enemy_hero() {
    let push = |level: u8, target: &dyn Fn(&Game, &mut State) -> EntityId| {
        let (g, mut st) = game(&["Sabina"], &["Brogan"]);
        st.heroes[0].level = level;
        let target = target(&g, &mut st);
        st.ctx.set(Key::VictimId, Val::Entity(target));
        run(
            &g,
            &mut st,
            vec![Step::PushUnit {
                target_key: Key::VictimId,
                distance_key: None,
                distance: 1,
            }],
        );
        st.request.map(|r| (r.kind, r.player))
    };
    let enemy_hero = |g: &Game, st: &mut State| {
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        put_next_to(g, st, brogan, me);
        brogan
    };
    let enemy_minion = |g: &Game, st: &mut State| {
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let minion = (0..st.entities.len() as EntityId)
            .find(|e| st.hero_of(*e).is_none() && st.team_of(g, *e) == st.team_of(g, brogan))
            .unwrap();
        put_next_to(g, st, minion, me);
        minion
    };
    let asked = Some((ReqKind::SelectCard, goa2::engine::Player::Hero(1)));
    assert_eq!(push(8, &enemy_hero), asked);
    assert_eq!(push(7, &enemy_hero), None, "a ultimate só vale no nível 8");
    assert_eq!(push(8, &enemy_minion), None, "lacaio não conta");
}

/// `AdjacentToObstaclesFilter` (Brynn): conta as 6 vizinhas que são terreno, unidade, ficha ou
/// borda do mapa; a ultimate Over the Top (nível 8, virada para cima) faz todo herói inimigo
/// passar, e o lacaio só pela geografia.
#[test]
fn adjacent_to_obstacles_and_over_the_top() {
    let (g, mut st) = game(&["Brynn"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let obstacles = |st: &State, t: u16| {
        g.board.neighbors[t as usize]
            .iter()
            .filter(|n| {
                n.is_none_or(|n| g.board.tile(n).terrain || st.occupant[n as usize].is_some())
            })
            .count()
    };
    let free =
        |st: &State, t: &u16| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain;
    let tiles = 0..g.board.tiles.len() as u16;
    let with = |n: usize| {
        tiles
            .clone()
            .find(|t| free(&st, t) && obstacles(&st, *t) == n)
    };
    let (open, wall, tight) = (with(0).unwrap(), with(2).unwrap(), with(3).unwrap());
    let at_least = |n: u8, st: &State, c: Cand| {
        Filter::AdjacentToObstacles { min_count: n }
            .bind(&g, st)
            .check(&g, st, c)
    };
    let passes = |st: &State, e: EntityId| at_least(3, st, Cand::Entity(e));
    st.place(brogan, open);
    assert!(!passes(&st, brogan));
    st.place(brogan, tight);
    assert!(passes(&st, brogan), "3 obstáculos é o mínimo");
    st.place(brogan, wall);
    assert!(!passes(&st, brogan), "2 não basta");
    assert!(at_least(2, &st, Cand::Entity(brogan)));
    // A casa também é candidata, medida da mesma forma.
    assert!(at_least(3, &st, Cand::Tile(tight)));

    // Over the Top: nível 8 e a ultimate virada para cima.
    let ultimate = g.heroes[0].ultimate.unwrap();
    st.place(brogan, open);
    st.heroes[0].level = 8;
    st.cards[ultimate as usize].facedown = true;
    assert!(!passes(&st, brogan), "a ultimate está virada para baixo");
    st.cards[ultimate as usize].facedown = false;
    assert!(passes(&st, brogan), "herói inimigo passa em qualquer lugar");
    assert!(!passes(&st, me), "o próprio herói não é inimigo");
    let minion = (0..st.entities.len() as EntityId)
        .find(|e| st.pos[*e as usize].is_some() && st.hero_of(*e).is_none())
        .unwrap();
    let minion_tile = st.pos[minion as usize].unwrap();
    assert_eq!(passes(&st, minion), obstacles(&st, minion_tile) >= 3);
    st.heroes[0].level = 7;
    assert!(!passes(&st, brogan), "abaixo do nível 8 não vale");
}
