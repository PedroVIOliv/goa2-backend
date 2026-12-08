//! As peças da fundação que nenhuma partida gravada exercita ainda, testadas direto. Isto
//! confere o que o código faz contra a leitura do Python, não contra o Python rodando: a
//! conferência de verdade vem com as partidas dos heróis que usam cada peça.

use goa2::data::{Action, Stat};
use goa2::domain::board::{Board, MinionType, SpawnKind};
use goa2::domain::state::{EntityId, EntityKind, Game, GameType, State, create_game};
use goa2::engine::active::{
    ActiveEffect, AffectsFilter, DurationType, EffectScope, EffectType, Shape, create_effect,
};
use goa2::engine::combat::is_immune_to_actor;
use goa2::engine::context::{Key, Val};
use goa2::engine::filters::{Cand, Filter};
use goa2::engine::rules::{can_perform_action, is_terrain_hex};
use goa2::engine::steps::selection::MultiSelect;
use goa2::engine::steps::utility::{Comparison, CountStep, ForEach};
use goa2::engine::steps::{SelectStep, Step};
use goa2::engine::{Choice, ReqKind, Sel, UnitRef, process_stack, submit_input};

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
    let movement = |st: &State| goa2::engine::rules::computed_stat(&g, st, me, Stat::Movement, 3);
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
    assert_eq!(
        goa2::engine::rules::computed_stat(&g, &st, me, Stat::Range, 2),
        3
    );

    // Sabina, Big Sodding Gun: +2 de ataque, só com carta básica de ataque em jogo.
    let (g, mut st) = game(&["Sabina"], &["Brogan"]);
    let me = st.hero_entity(0);
    st.heroes[0].level = 8;
    let attack = |st: &State| goa2::engine::rules::computed_stat(&g, st, me, Stat::Attack, 4);
    assert_eq!(attack(&st), 4, "sem carta do turno, a aura não vale");
    let basic = |c: &u16| goa2::engine::rules::is_basic(&g, *c);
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
    let defense =
        |st: &State, unit| goa2::engine::rules::computed_stat(&g, st, unit, Stat::Defense, 3);
    let boost = effect(EffectType::AreaStatModifier, Some(Stat::Defense));
    create_effect(&g, &mut st, boost);
    assert_eq!(defense(&st, me), 6);
    assert_eq!(defense(&st, brogan), 3);
    st.turn += 1;
    assert_eq!(defense(&st, me), 3, "o efeito é deste turno");
    st.turn -= 1;

    // DOUBLE_ITEMS: o bônus de item de quem criou o efeito vale em dobro.
    let attack = |st: &State| goa2::engine::rules::computed_stat(&g, st, me, Stat::Attack, 2);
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
    let direct = Filter::ChargeAnchor { heroes_only: false }.bind(&g, &st);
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
                expected: goa2::engine::filters::UnitKind::Hero,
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
                collision_key: None,
                source_key: None,
                ignore_obstacles: false,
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

/// Wasp, Static Barrier (`STATIC_BARRIER`): herói inimigo fora do raio vê as casas de dentro
/// como obstáculo; herói inimigo dentro do raio vê as de fora. Aliado, lacaio e efeito de outro
/// turno não sofrem.
#[test]
fn static_barrier_turns_empty_hexes_into_obstacles_for_enemy_heroes() {
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let minion = (0..st.entities.len() as EntityId)
        .find(|e| st.hero_of(*e).is_none() && st.team_of(&g, *e) == st.team_of(&g, brogan))
        .unwrap();
    let hex = |t: u16| g.board.tile(t).hex;
    let origin = st.pos[me as usize].unwrap();
    // Uma casa livre a `d` casas da Wasp.
    let free_at = |st: &State, d: u8| {
        (0..g.board.tiles.len() as u16)
            .find(|t| {
                st.occupant[*t as usize].is_none()
                    && !g.board.tile(*t).terrain
                    && hex(*t).distance(hex(origin)) == d
            })
            .unwrap()
    };
    let (near, far) = (free_at(&st, 1), free_at(&st, 5));
    let scope = EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: None,
        affects: AffectsFilter::EnemyHeroes,
    };
    let barrier = ActiveEffect {
        source: me,
        is_active: true,
        barrier_radius: 2,
        barrier_origin: Some(me),
        ..ActiveEffect::new(EffectType::StaticBarrier, scope, DurationType::ThisTurn)
    };
    let obstacle =
        |st: &State, tile, actor| goa2::engine::rules::is_obstacle_for_actor(&g, st, tile, actor);
    // Sem o efeito, nenhuma casa vazia é obstáculo.
    st.place(brogan, far);
    assert!(!obstacle(&st, near, Some(brogan)));
    create_effect(&g, &mut st, barrier);
    // Brogan fora do raio: o de dentro é obstáculo, o de fora não.
    assert!(obstacle(&st, near, Some(brogan)));
    assert!(!obstacle(&st, free_at(&st, 4), Some(brogan)));
    // Sem ator, vale quem age (a Wasp, aliada do efeito).
    assert!(!obstacle(&st, near, None));
    // A Wasp e o lacaio não sofrem.
    assert!(!obstacle(&st, free_at(&st, 3), Some(me)));
    assert!(!obstacle(&st, near, Some(minion)));
    // Brogan dentro do raio: o de fora é obstáculo, o de dentro não.
    let inside = free_at(&st, 2);
    st.place(brogan, inside);
    assert!(obstacle(&st, free_at(&st, 4), Some(brogan)));
    assert!(!obstacle(&st, near, Some(brogan)));
    // O efeito é deste turno.
    st.turn += 1;
    assert!(!obstacle(&st, free_at(&st, 4), Some(brogan)));
}

/// Wasp, Magnetic Dagger: depois do ataque, unidades inimigas no raio não podem ser trocadas nem
/// colocadas por elas mesmas nem por heróis inimigos (mover e empurrar seguem livres), neste turno.
#[test]
fn magnetic_dagger_blocks_enemy_placement_and_swaps_in_radius() {
    use goa2::engine::active::DisplacementType::{Move, Place, Push, Swap};
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    let card = g.heroes[0]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].effect_id == "magnetic_dagger")
        .unwrap();
    let radius = goa2::effects::compute_card_stats(&g, &st, me, card)
        .radius
        .unwrap();
    // O último passo da carta é a criação do efeito (o ataque, antes dele, pede alvo).
    let steps = goa2::effects::get_steps(&g, &st, 0, card);
    st.stack.push(steps.into_iter().last().unwrap());
    process_stack(&g, &mut st);
    let can = |st: &State, actor, kind| {
        goa2::engine::rules::can_be_displaced(&g, st, brogan, actor, kind)
    };
    assert!(!can(&st, brogan, Place) && !can(&st, brogan, Swap));
    assert!(can(&st, brogan, Move) && can(&st, brogan, Push));
    assert!(can(&st, me, Place), "quem criou o efeito não é bloqueado");
    // `PlaceUnitStep` sem ator (o deslocamento de fim de rodada): quem age é a própria unidade
    // (`current_actor_id or target_unit_id`), então o Brogan não é colocado dentro do raio.
    let place = |st: &mut State, actor| {
        let spot = free_tile_at(&g, st, brogan, 1);
        st.current_actor = actor;
        run(
            &g,
            st,
            vec![Step::PlaceUnit {
                unit: UnitRef::Id(brogan),
                destination_key: Key::TargetHex,
                target_hex: Some(g.board.tile(spot).hex),
            }],
        );
        st.pos[brogan as usize] == Some(spot)
    };
    assert!(!place(&mut st, None), "o efeito vale sem ator");
    assert!(place(&mut st, Some(me)), "o ator dono do efeito coloca");
    st.current_actor = Some(me);
    // Fora do raio, vale tudo.
    let hex = |t: u16| g.board.tile(t).hex;
    let outside = (0..g.board.tiles.len() as u16)
        .find(|t| {
            st.occupant[*t as usize].is_none()
                && !g.board.tile(*t).terrain
                && i32::from(hex(*t).distance(hex(st.pos[me as usize].unwrap()))) > radius
        })
        .unwrap();
    st.place(brogan, outside);
    assert!(can(&st, brogan, Place) && can(&st, brogan, Swap));
}

/// Wasp, Stop/Reflect/Deflect Projectiles (`build_defense_steps`, `build_on_block_steps`): contra
/// ataque à distância o bloqueio é automático e, no Reflect, o atacante descarta uma carta (no
/// Deflect, o atacante não é alvo); contra ataque corpo a corpo a defesa é inválida e nada
/// acontece depois.
#[test]
fn projectile_cards_block_only_ranged_attacks() {
    // Brogan ataca a Wasp, ao lado dele, e ela defende com a carta; devolve o que o motor pede depois.
    let defend = |effect: &str, ranged: bool| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        put_next_to(&g, &mut st, brogan, me);
        let card = g.heroes[0]
            .deck
            .clone()
            .find(|c| g.cards[*c as usize].effect_id == effect)
            .unwrap();
        st.heroes[0].hand = vec![card];
        st.cards[card as usize].facedown = false;
        st.current_actor = Some(brogan);
        st.ctx.set(Key::VictimId, Val::Entity(me));
        run(
            &g,
            &mut st,
            vec![Step::AttackSequence(Box::new(
                goa2::engine::combat::AttackSequence {
                    is_ranged: ranged,
                    target_id_key: Some(Key::VictimId),
                    ..goa2::engine::combat::AttackSequence::new(1, 3)
                },
            ))],
        );
        let req = st.request.clone().unwrap();
        assert_eq!(req.kind, ReqKind::SelectCardOrPass);
        submit_input(&mut st, Sel::Card(card)).unwrap();
        process_stack(&g, &mut st);
        let blocked = st.ctx.get(Key::BlockSucceeded).cloned();
        (st.request.clone(), blocked, brogan)
    };
    let me = goa2::engine::Player::Hero(0);
    // Reflect contra ataque à distância: bloqueia e a Wasp escolhe quem descarta (opcional).
    let (req, blocked, brogan) = defend("reflect_projectiles", true);
    assert_eq!(blocked, Some(Val::Bool(true)));
    let req = req.expect("o Reflect pede o herói que descarta");
    assert_eq!((req.kind, req.player), (ReqKind::SelectUnit, me));
    assert_eq!(req.options, vec![Sel::Entity(brogan)]);
    assert!(req.can_skip);
    // Corpo a corpo: a defesa é inválida, o bloqueio falha e não há "se bloquear".
    let (req, blocked, _) = defend("reflect_projectiles", false);
    assert_eq!(blocked, Some(Val::Bool(false)));
    assert!(req.is_none_or(|r| r.kind != ReqKind::SelectUnit));
    // Deflect: o atacante é o único herói inimigo, então não há a quem pedir.
    let (req, blocked, _) = defend("deflect_projectiles", true);
    assert_eq!(blocked, Some(Val::Bool(true)));
    assert!(req.is_none());
    // Stop Projectiles bloqueia e só.
    let (req, blocked, _) = defend("stop_projectiles", true);
    assert_eq!(blocked, Some(Val::Bool(true)));
    assert!(req.is_none());
}

/// `PushUnitStep.collision_output_key`: guarda se o empurrão parou na borda ou num obstáculo.
#[test]
fn push_reports_whether_it_collided() {
    let push = |distance: i32| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        put_next_to(&g, &mut st, brogan, me);
        st.ctx.set(Key::VictimId, Val::Entity(brogan));
        run(
            &g,
            &mut st,
            vec![Step::PushUnit {
                target_key: Key::VictimId,
                distance_key: None,
                distance,
                collision_key: Some(Key::PushCollision),
                source_key: None,
                ignore_obstacles: false,
            }],
        );
        st.ctx.get(Key::PushCollision).cloned()
    };
    assert_eq!(push(0), Some(Val::Bool(false)), "sem andar, sem colisão");
    assert_eq!(push(60), Some(Val::Bool(true)), "o mapa acaba antes");
}

/// `n` casas vazias perto da unidade, na ordem do tabuleiro.
fn empty_hexes(g: &Game, st: &State, near: EntityId, n: usize) -> Vec<goa2::domain::board::Hex> {
    let origin = g.board.tile(st.pos[near as usize].unwrap()).hex;
    let free: Vec<_> = (g.board.py_order.iter().copied())
        .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .map(|t| g.board.tile(t).hex)
        .filter(|h| origin.distance(*h) <= 3)
        .take(n)
        .collect();
    assert_eq!(free.len(), n);
    free
}

/// F3, fichas: colocar (dono, saída, estoque esgotado), o filtro por tipo, mover, tirar e a
/// limpeza do fim da rodada.
#[test]
fn tokens_place_overflow_move_remove_and_clear() {
    use goa2::domain::state::TokenType;
    use goa2::engine::steps::markers::{MoveToken, PlaceToken};
    let (g, mut st) = game(&["Wuk"], &["Brogan"]);
    let me = st.hero_entity(0);
    let hexes = empty_hexes(&g, &st, me, 6);
    let tile = |h| g.board.tile_at(h).unwrap();
    let place = |st: &mut State, token_type, h| {
        st.ctx.set(Key::TargetHex, Val::Hex(h));
        let step = PlaceToken {
            output_key: Some(Key::TargetId),
            ..PlaceToken::new(token_type, Key::TargetHex)
        };
        run(&g, st, vec![step.into()]);
    };
    let trees = st.token_pool[TokenType::Tree as usize].clone();
    assert_eq!(trees.len(), 3);
    for (i, h) in hexes[..3].iter().enumerate() {
        place(&mut st, TokenType::Tree, *h);
        // As fichas saem do estoque na ordem de criação.
        assert_eq!(st.pos[trees[i] as usize], Some(tile(*h)));
        assert_eq!(st.entities[trees[i] as usize].owner, Some(0));
        assert_eq!(st.ctx.get(Key::TargetId), Some(&Val::Entity(trees[i])));
    }
    // Casa ocupada: nada acontece.
    place(&mut st, TokenType::Tree, hexes[0]);
    assert!(st.request.is_none());

    // Estoque esgotado: o dono escolhe qual sai, e é ela que vai para a casa nova.
    place(&mut st, TokenType::Tree, hexes[3]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.kind, ReqKind::SelectUnitOrToken);
    assert!(!request.can_skip);
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        "Select a tree token to remove from the board."
    );
    assert_eq!(request.options.len(), 3);
    submit_input(&mut st, Sel::Entity(trees[1])).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(st.pos[trees[1] as usize], Some(tile(hexes[3])));
    assert_eq!(st.occupant[tile(hexes[1]) as usize], None);

    // O filtro por tipo.
    let passes = |f: Filter, e: EntityId| f.bind(&g, &st).check(&g, &st, Cand::Entity(e));
    assert!(passes(Filter::TokenType(Some(TokenType::Tree)), trees[0]));
    assert!(passes(Filter::TokenType(None), trees[0]));
    assert!(!passes(
        Filter::TokenType(Some(TokenType::Zombie)),
        trees[0]
    ));
    assert!(!passes(Filter::TokenType(None), me));

    // Mover: até 1 casa, para casa vazia; destino ocupado ou longe demais não move.
    let from = st.pos[trees[0] as usize].unwrap();
    let step_to = g.board.neighbors[from as usize]
        .iter()
        .flatten()
        .copied()
        .find(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .unwrap();
    let move_to = |st: &mut State, h, range| {
        st.ctx.set(Key::TargetId, Val::Entity(trees[0]));
        st.ctx.set(Key::TargetHex, Val::Hex(h));
        let step = MoveToken::new(Key::TargetId, Key::TargetHex, range);
        run(&g, st, vec![step.into()]);
    };
    move_to(&mut st, g.board.tile(step_to).hex, 1);
    assert_eq!(st.pos[trees[0] as usize], Some(step_to));
    move_to(&mut st, hexes[3], 9);
    assert_eq!(st.pos[trees[0] as usize], Some(step_to), "casa ocupada");
    move_to(&mut st, g.board.tile(step_to).hex, 0);
    assert_eq!(st.pos[trees[0] as usize], Some(step_to), "a mesma casa");

    // Tirar leva os efeitos presos à ficha.
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(trees[0]),
        affects: AffectsFilter::SelfOnly,
    };
    let bound = ActiveEffect {
        source: me,
        is_active: true,
        ..ActiveEffect::new(EffectType::AreaStatModifier, scope, DurationType::Passive)
    };
    create_effect(&g, &mut st, bound);
    assert_eq!(st.active_effects.len(), 1);
    let remove = Step::RemoveToken {
        token: UnitRef::Id(trees[0]),
    };
    run(&g, &mut st, vec![remove]);
    assert_eq!(st.pos[trees[0] as usize], None);
    assert!(st.active_effects.is_empty());

    // Fim da rodada: a Magma sai, a Tree fica.
    place(&mut st, TokenType::Magma, hexes[4]);
    let magma = st.ctx.entity(Key::TargetId).unwrap();
    assert!(st.pos[magma as usize].is_some());
    run(&g, &mut st, vec![Step::EndPhaseCleanup]);
    assert_eq!(st.pos[magma as usize], None);
    assert!(st.pos[trees[1] as usize].is_some());
    assert!(st.pos[trees[2] as usize].is_some());
}

/// Mind Grip da NebKher copiando uma carta que põe Totem (escrita com `is_immune_to_enemy_actions`):
/// o Illusion posto no lugar não herda a imunidade, mas o que sai depois do descarte do excedente
/// herda (o Python refaz o passo já com o tipo trocado, e ele deixa de contar como trocado).
/// Achado pela caça da Tali no `across_the_river` (a ficha `immune` da foto).
#[test]
fn mind_grip_overflow_illusion_inherits_the_written_immunity() {
    use goa2::domain::state::TokenType;
    use goa2::engine::steps::markers::PlaceToken;
    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    let me = st.hero_entity(0);
    st.ctx.set(Key::SubstitutionActorId, Val::Entity(me));
    st.ctx.set(Key::TokenTypeOverride, Val::Str("illusion"));
    let hexes = empty_hexes(&g, &st, me, 4);
    let place = |st: &mut State, h| {
        st.ctx.set(Key::TargetHex, Val::Hex(h));
        let step = PlaceToken {
            output_key: Some(Key::TargetId),
            immune: true,
            ..PlaceToken::new(TokenType::Totem, Key::TargetHex)
        };
        run(&g, st, vec![step.into()]);
    };
    let illusions = st.token_pool[TokenType::Illusion as usize].clone();
    assert_eq!(illusions.len(), 3);
    for h in &hexes[..3] {
        place(&mut st, *h);
        let placed = st.ctx.entity(Key::TargetId).unwrap();
        assert!(!st.entities[placed as usize].immune, "troca: ficha comum");
    }
    // Estoque esgotado: o dono tira uma, e a que entra no lugar sai imune.
    place(&mut st, hexes[3]);
    submit_input(&mut st, Sel::Entity(illusions[1])).unwrap();
    process_stack(&g, &mut st);
    let tile = g.board.tile_at(hexes[3]).unwrap();
    assert_eq!(st.pos[illusions[1] as usize], Some(tile));
    assert!(st.entities[illusions[1] as usize].immune);
    assert!(!st.entities[illusions[0] as usize].immune);
}

/// MINION_BATTLE_EXCLUSION (Claim Dominance do Wuk): o lacaio inimigo ao lado dele, na zona de
/// batalha, não conta na batalha de lacaios. As partidas gravadas criam o efeito, mas nunca com
/// lacaio ao lado na hora da batalha (a conferência passa com a redução zerada).
#[test]
fn minion_battle_exclusion_removes_adjacent_enemy_minions_from_the_count() {
    let (g, mut st) = game(&["Wuk"], &["Brogan"]);
    let me = st.hero_entity(0);
    let zone = st.battle_zones[0];
    run(&g, &mut st, vec![Step::MinionBattle]);
    assert!(st.request.is_none(), "a partida começa empatada");

    // O Wuk vai para uma casa vazia da zona ao lado de um lacaio azul.
    let in_zone = |t: &u16| g.board.tile(*t).zone == Some(zone);
    let (minion, spot) = st.minions[1]
        .iter()
        .filter_map(|m| st.pos[*m as usize].map(|p| (*m, p)))
        .filter(|(_, p)| in_zone(p))
        .find_map(|(m, p)| {
            let free = g.board.neighbors[p as usize]
                .iter()
                .flatten()
                .copied()
                .find(|t| {
                    in_zone(t) && st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain
                })?;
            Some((m, free))
        })
        .unwrap();
    st.place(me, spot);
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(me),
        affects: AffectsFilter::SelfOnly,
    };
    let exclusion = ActiveEffect {
        source: me,
        max_value: Some(2),
        is_active: true,
        ..ActiveEffect::new(
            EffectType::MinionBattleExclusion,
            scope,
            DurationType::Passive,
        )
    };
    create_effect(&g, &mut st, exclusion);
    // Lacaios azuis ao lado (o teto é 2): cada um sai da contagem azul.
    let adjacent = g.board.neighbors[spot as usize]
        .iter()
        .flatten()
        .filter(|t| in_zone(t))
        .filter_map(|t| st.occupant[*t as usize])
        .filter(|o| st.minions[1].contains(o))
        .count()
        .min(2);
    assert!(adjacent >= 1 && st.minions[1].contains(&minion));
    run(&g, &mut st, vec![Step::MinionBattle]);
    let request = st.request.clone().expect("o azul perde a batalha");
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        format!("Team BLUE, choose a minion to remove ({adjacent} remaining).")
    );
}

/// DELAYED_TRIGGER no fim da rodada (Final Embrace): os passos de encerramento rodam antes da
/// batalha de lacaios, agindo como quem criou o efeito. As partidas gravadas criam o gatilho,
/// mas nunca com lacaio ao lado (a seleção obrigatória sem candidato aborta até a fronteira).
#[test]
fn delayed_trigger_runs_its_finishing_steps_before_the_minion_battle() {
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    // Um lacaio comum: o pesado é imune enquanto tem outro lacaio do time ao lado.
    let minion = *st.minions[1]
        .iter()
        .find(|m| {
            matches!(
                st.entities[**m as usize].kind,
                EntityKind::Minion {
                    kind: MinionType::Melee,
                    ..
                }
            )
        })
        .unwrap();
    put_next_to(&g, &mut st, me, minion);
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: None,
        affects: AffectsFilter::AllUnits,
    };
    let trigger = ActiveEffect {
        source: me,
        is_active: true,
        finishing_steps: vec![
            SelectStep::unit(
                "Select enemy melee or ranged minion to defeat (Final Embrace)",
                Key::FinalEmbraceVictim,
                vec![Filter::enemy(), Filter::within(1)],
            )
            .into(),
            Step::DefeatUnit {
                victim: UnitRef::Key(Key::FinalEmbraceVictim),
                killer: Some(me),
                assist_multiplier: 1,
            }
            .into(),
        ],
        ..ActiveEffect::new(EffectType::DelayedTrigger, scope, DurationType::ThisRound)
    };
    create_effect(&g, &mut st, trigger);
    st.current_actor = Some(brogan);
    run(&g, &mut st, vec![Step::EndPhase]);
    let request = st.request.clone().expect("o gatilho pede a vítima");
    assert_eq!(st.current_actor, Some(me), "age quem criou o efeito");
    assert!(request.options.contains(&Sel::Entity(minion)));
    assert!(
        st.active_effects.is_empty(),
        "o efeito acaba antes dos passos"
    );
    assert!(
        st.stack
            .iter()
            .any(|f| matches!(f.step, Step::MinionBattle)),
        "a batalha espera os passos"
    );
    submit_input(&mut st, Sel::Entity(minion)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.pos[minion as usize], None);
}

/// DELAYED_TRIGGER de turno: com passos de encerramento, o avanço do turno espera por eles
/// (`AdvanceTurnStep`), e os efeitos do turno só saem depois.
#[test]
fn delayed_trigger_of_the_turn_defers_the_turn_advance() {
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let me = st.hero_entity(0);
    let scope = || EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: None,
        affects: AffectsFilter::AllUnits,
    };
    let trigger = ActiveEffect {
        source: me,
        is_active: true,
        finishing_steps: vec![
            Step::SetContextFlag {
                key: Key::HasAdjacentEnemy,
                value: Val::Int(1),
            }
            .into(),
        ],
        ..ActiveEffect::new(EffectType::DelayedTrigger, scope(), DurationType::ThisTurn)
    };
    let plain = ActiveEffect {
        source: me,
        is_active: true,
        ..ActiveEffect::new(
            EffectType::PlacementPrevention,
            scope(),
            DurationType::ThisTurn,
        )
    };
    create_effect(&g, &mut st, trigger);
    create_effect(&g, &mut st, plain);
    let turn = st.turn;
    goa2::engine::phases::end_turn(&g, &mut st);
    assert_eq!(st.turn, turn, "o turno espera os passos");
    assert_eq!(
        st.active_effects.len(),
        2,
        "os efeitos do turno ficam até o avanço"
    );
    process_stack(&g, &mut st);
    assert!(st.ctx.truthy(Key::HasAdjacentEnemy));
    assert_eq!(st.turn, turn + 1);
    assert!(st.active_effects.is_empty());
}

/// PETRIFY (Turn into Statues): no próximo turno, o herói inimigo no raio conta como terreno
/// e não pode se mover nem viajar. As partidas gravadas criam o efeito sem consultar o terreno
/// (nenhum filtro portado lê `is_terrain_hex`).
#[test]
fn petrify_turns_enemy_heroes_in_radius_into_terrain_that_cannot_move() {
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    let statues = ActiveEffect {
        source: me,
        is_active: true,
        restrictions: [Action::Movement, Action::FastTravel].into(),
        ..ActiveEffect::new(
            EffectType::Petrify,
            EffectScope {
                shape: Shape::Radius,
                range: 2,
                origin: Some(me),
                affects: AffectsFilter::EnemyHeroes,
            },
            DurationType::NextTurn,
        )
    };
    create_effect(&g, &mut st, statues);
    let terrain = |st: &State, e: EntityId| is_terrain_hex(&g, st, st.pos[e as usize].unwrap());
    let moves = |st: &State, e: EntityId, a: Action| can_perform_action(&g, st, e, a, None);
    assert!(!terrain(&st, brogan), "só vale no turno seguinte");
    st.turn += 1;
    assert!(terrain(&st, brogan));
    assert!(!terrain(&st, me));
    assert!(!moves(&st, brogan, Action::Movement));
    assert!(!moves(&st, brogan, Action::FastTravel));
    assert!(moves(&st, me, Action::Movement));
    st.turn += 1;
    assert!(!terrain(&st, brogan));
}

/// `CountAdjacentEnemiesStep` (Threatening Slash e família): `max(0, inimigos ao lado -
/// subtract) * multiplier`. As partidas gravadas não mudam com o bônus zerado.
#[test]
fn count_adjacent_enemies_scales_and_never_goes_negative() {
    let (g, mut st) = game(&["Xargatha"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let count = |st: &mut State, multiplier, subtract| {
        run(
            &g,
            st,
            vec![Step::CountAdjacentEnemies {
                output_key: Key::AdjAtkBonus,
                multiplier,
                subtract,
            }],
        );
        st.ctx.get(Key::AdjAtkBonus).cloned()
    };
    assert_eq!(
        count(&mut st, 3, 1),
        Some(Val::Int(0)),
        "sem inimigo ao lado"
    );
    put_next_to(&g, &mut st, brogan, me);
    let minion = st.minions[1][1];
    put_next_to(&g, &mut st, minion, me);
    let friend = st.minions[0][1];
    put_next_to(&g, &mut st, friend, me);
    assert_eq!(
        count(&mut st, 2, 1),
        Some(Val::Int(2)),
        "2 inimigos, menos o alvo, vezes 2"
    );
    assert_eq!(count(&mut st, 1, 0), Some(Val::Int(2)));
}

/// `minion_only` e `battle_zone_only` dos filtros de ponto de nascimento (Whisper, Dodger): o
/// ponto de herói não conta como de lacaio, e fora da zona de batalha o vizinho não conta.
#[test]
fn spawn_point_filters_count_only_minion_spawns_and_the_battle_zone() {
    let (g, st) = game(&["Xargatha"], &["Brogan"]);
    let check = |f: Filter, t: u16| f.bind(&g, &st).check(&g, &st, Cand::Tile(t));
    let kind = |t: u16| {
        g.board
            .tile(t)
            .spawn
            .map(|i| g.board.spawn_points[i as usize].kind)
    };
    let tiles = 0..g.board.tiles.len() as u16;
    let hero_spawn = tiles
        .clone()
        .find(|t| kind(*t) == Some(SpawnKind::Hero))
        .unwrap();
    let on = |minion_only| Filter::SpawnPoint {
        has_spawn_point: true,
        minion_only,
    };
    assert!(check(on(false), hero_spawn));
    assert!(!check(on(true), hero_spawn));
    let next_to = |minion_only, battle_zone_only| Filter::AdjacentSpawnPoint {
        is_empty: false,
        must_not_have: false,
        battle_zone_only,
        minion_only,
    };
    // Uma casa ao lado de ponto de lacaio fora da zona de batalha, e de nenhum outro.
    let zone_of = |t: u16| g.board.tile(t).zone;
    let outside = tiles
        .clone()
        .find(|t| {
            let spawns: Vec<u16> = g.board.neighbors[*t as usize]
                .iter()
                .flatten()
                .copied()
                .filter(|n| kind(*n).is_some())
                .collect();
            !spawns.is_empty()
                && spawns.iter().all(|n| {
                    matches!(kind(*n), Some(SpawnKind::Minion(_)))
                        && zone_of(*n).is_some_and(|z| !st.battle_zones.contains(&z))
                })
        })
        .unwrap();
    assert!(check(next_to(true, false), outside));
    assert!(!check(next_to(true, true), outside));
}

/// Uma reta de `n` casas livres e sem terreno no tabuleiro: as casas, da primeira à última.
fn free_line(g: &Game, st: &State, n: usize) -> Vec<u16> {
    let free = |t: u16| st.occupant[t as usize].is_none() && !g.board.tile(t).terrain;
    (0..g.board.tiles.len() as u16)
        .flat_map(|t0| (0..6).map(move |dir| (t0, dir)))
        .find_map(|(t0, dir)| {
            let mut line = vec![t0];
            while line.len() < n {
                let next = g
                    .board
                    .tile_at(g.board.tile(*line.last()?).hex.neighbor(dir))?;
                line.push(next);
            }
            line.iter().all(|t| free(*t)).then_some(line)
        })
        .unwrap()
}

/// `PushUnitStep(ignore_obstacles=True)` (Blunt Force, Send Flying): passa por cima do
/// obstáculo e para na última casa livre; sem a opção, para nele.
#[test]
fn push_ignoring_obstacles_lands_on_the_last_free_space() {
    let push = |distance: i32, ignore_obstacles: bool| {
        let (g, mut st) = game(&["Garrus"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 5);
        st.place(me, line[0]);
        st.place(brogan, line[1]);
        st.place(st.minions[0][0], line[2]);
        st.ctx.set(Key::VictimId, Val::Entity(brogan));
        run(
            &g,
            &mut st,
            vec![Step::PushUnit {
                target_key: Key::VictimId,
                distance_key: None,
                distance,
                collision_key: Some(Key::PushCollision),
                source_key: None,
                ignore_obstacles,
            }],
        );
        let at = line
            .iter()
            .position(|t| st.pos[brogan as usize] == Some(*t));
        (at, st.ctx.get(Key::PushCollision).cloned())
    };
    assert_eq!(push(3, true), (Some(4), Some(Val::Bool(false))));
    assert_eq!(push(3, false), (Some(1), Some(Val::Bool(true))));
    // O caminho acaba no obstáculo: volta para a última casa livre, e conta como colisão.
    assert_eq!(push(1, true), (Some(1), Some(Val::Bool(true))));
}

/// `charge_anchor_filter(heroes_only=True)` (dash da Garrus): só herói inimigo serve de âncora.
#[test]
fn charge_anchor_for_heroes_ignores_enemy_minions() {
    let (g, mut st) = game(&["Garrus"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 4);
    st.place(me, line[0]);
    st.place(st.minions[1][1], line[2]);
    st.place(brogan, line[3]);
    let any = Filter::ChargeAnchor { heroes_only: false }.bind(&g, &st);
    let heroes = Filter::ChargeAnchor { heroes_only: true }.bind(&g, &st);
    let tiles: Vec<u16> = (0..g.board.tiles.len() as u16).collect();
    // Toda casa ao lado do Brogan serve às duas; alguma ao lado só do lacaio, só à geral.
    assert!(
        tiles
            .iter()
            .all(|t| !heroes.check(&g, &st, Cand::Tile(*t)) || any.check(&g, &st, Cand::Tile(*t)))
    );
    assert!(heroes.check(&g, &st, Cand::Tile(line[2])));
    let minion_only = tiles
        .iter()
        .filter(|t| any.check(&g, &st, Cand::Tile(**t)) && !heroes.check(&g, &st, Cand::Tile(**t)));
    assert!(minion_only.count() > 0);
}

/// `push_action_context`/`restore_action_context`: a ação aninhada troca as chaves da carta e
/// devolve as de fora, inclusive a ausência delas.
#[test]
fn nested_action_context_is_saved_and_restored() {
    let (_, mut st) = game(&["Garrus"], &["Brogan"]);
    let owner = st.hero_entity(0);
    st.ctx
        .set(Key::CurrentActionType, Val::Action(Action::Skill));
    st.ctx.set(Key::CurrentCardId, Val::Card(3));
    st.ctx.set(Key::RepeatedAction, Val::Bool(true));
    st.ctx.push_action_context(Action::Attack, 7, owner);
    assert_eq!(st.ctx.get(Key::CurrentCardId), Some(&Val::Card(7)));
    assert_eq!(st.ctx.get(Key::PerformingCardId), Some(&Val::Card(7)));
    assert_eq!(
        st.ctx.get(Key::RepeatedAction),
        Some(&Val::Bool(true)),
        "fica"
    );
    st.ctx.remove(Key::RepeatedAction);
    st.ctx.push_action_context(Action::Movement, 9, owner);
    assert_eq!(st.performing_card(0), Some(9));
    st.ctx.restore_action_context();
    assert_eq!(st.performing_card(0), Some(7));
    assert!(
        st.ctx.get(Key::RepeatedAction).is_none(),
        "a ausência também volta"
    );
    st.ctx.restore_action_context();
    let mut back = st.ctx.clone();
    assert_eq!(
        back.remove(Key::CurrentActionType),
        Some(Val::Action(Action::Skill))
    );
    assert_eq!(back.remove(Key::CurrentCardId), Some(Val::Card(3)));
    assert_eq!(back.remove(Key::RepeatedAction), Some(Val::Bool(true)));
    assert!(
        back.is_empty(),
        "sem pilha e sem chaves da aninhada: {back:?}"
    );
}

/// Aborto dentro de uma ação aninhada (`_clear_to_finalize`): a do próprio herói para a ação
/// inteira e devolve o contexto; a de outro herói (`other_hero_action`) para só ela, e a ação de
/// fora continua.
#[test]
fn abort_inside_a_nested_action_unwinds_its_context() {
    let abort = |other_hero_action: bool| {
        let (g, mut st) = game(&["Garrus"], &["Brogan"]);
        st.ctx.set(Key::CurrentCardId, Val::Card(3));
        st.ctx
            .push_action_context(Action::Attack, 7, st.hero_entity(0));
        // Seleção obrigatória sem candidato nenhum: aborta.
        let nobody = SelectStep::unit("x", Key::VictimId, vec![Filter::within(0)]);
        run(
            &g,
            &mut st,
            vec![
                Step::Select(Box::new(nobody)),
                Step::RestoreActionContext { other_hero_action },
                Step::SetContextFlag {
                    key: Key::ChoseCharge,
                    value: Val::Bool(true),
                },
                Step::ConfirmResolution { hero: 0 },
            ],
        );
        (
            st.ctx.get(Key::CurrentCardId).cloned(),
            st.ctx.get(Key::ActionContextStack).is_some(),
            st.ctx.truthy(Key::ChoseCharge),
        )
    };
    assert_eq!(abort(false), (Some(Val::Card(3)), false, false));
    assert_eq!(abort(true), (Some(Val::Card(3)), false, true));
}

/// `PerformPrimaryActionStep`: a ação primária da carta roda com ela como carta da ação (mira,
/// imunidade, ataque básico) e volta à de fora no fim.
#[test]
fn perform_primary_action_runs_the_card_as_a_nested_action() {
    let (g, mut st) = game(&["Garrus"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    put_next_to(&g, &mut st, brogan, me);
    let angry = (g.heroes[0].deck.clone())
        .find(|c| g.cards[*c as usize].effect_id == "angry_strike")
        .unwrap();
    st.cards[angry as usize].state = goa2::data::CardState::Discard;
    st.heroes[0].discard.push(angry);
    st.ctx.set(Key::CurrentCardId, Val::Card(3));
    st.ctx.set(Key::DiscardedCardId, Val::Card(angry));
    run(
        &g,
        &mut st,
        vec![Step::PerformPrimaryAction {
            card_key: Key::DiscardedCardId,
            hero: Some(0),
            exclude_target_key: None,
        }],
    );
    // Para no alvo do ataque, com a carta aninhada valendo.
    assert!(st.request.is_some());
    assert_eq!(st.ctx.get(Key::CurrentCardId), Some(&Val::Card(angry)));
    assert_eq!(
        st.ctx.get(Key::CurrentActionType),
        Some(&Val::Action(Action::Attack))
    );
    assert!(
        goa2::engine::combat::attack_is_basic(&g, &st, Some(me)),
        "Angry Strike é ouro"
    );
    assert!(matches!(
        st.stack.first().map(|f| &f.step),
        Some(Step::RestoreActionContext {
            other_hero_action: false
        })
    ));
}

/// Marcadores (F8): um de cada tipo, que muda de dono ao ser colocado de novo; Venom e Poison
/// somam o valor no ataque, na defesa e na iniciativa de quem os tem; o Bounty custa uma vida a
/// mais na derrota; todos voltam à reserva na derrota de quem os tem e no fim da rodada.
#[test]
fn markers_move_between_heroes_change_stats_and_return_to_supply() {
    use goa2::domain::state::MarkerType;
    let (g, mut st) = game(&["Arien", "Wasp"], &["Brogan", "Wuk"]);
    let (me, brogan, wuk) = (st.hero_entity(0), st.hero_entity(2), st.hero_entity(3));
    let attack = |st: &State, e| goa2::engine::rules::computed_stat(&g, st, e, Stat::Attack, 4);
    let place = |st: &mut State, marker, target, value| {
        st.ctx.set(Key::VictimId, Val::Entity(target));
        run(
            &g,
            st,
            vec![Step::PlaceMarker {
                marker,
                target: UnitRef::Key(Key::VictimId),
                value,
            }],
        );
    };
    place(&mut st, MarkerType::Poison, brogan, -2);
    assert_eq!(attack(&st, brogan), 2);
    assert_eq!(st.ctx.entity(Key::MarkerTargetId), Some(brogan));
    let has = Filter::HasMarker(MarkerType::Poison).bind(&g, &st);
    assert!(has.check(&g, &st, Cand::Entity(brogan)) && !has.check(&g, &st, Cand::Entity(wuk)));
    place(&mut st, MarkerType::Poison, wuk, -1);
    assert_eq!(
        (attack(&st, brogan), attack(&st, wuk)),
        (4, 3),
        "um só marcador"
    );
    place(&mut st, MarkerType::Bounty, brogan, 0);
    assert_eq!(attack(&st, brogan), 4, "o Bounty não mexe em valor");
    let lives = st.lives[1];
    run(
        &g,
        &mut st,
        vec![Step::DefeatUnit {
            victim: UnitRef::Id(brogan),
            killer: Some(me),
            assist_multiplier: 1,
        }],
    );
    assert_eq!(st.lives[1], lives - 2, "nível 1: 1 vida, +1 do Bounty");
    assert!(st.markers[MarkerType::Bounty as usize].is_none());
    assert!(
        st.markers[MarkerType::Poison as usize].is_some(),
        "o do Wuk fica"
    );
    run(
        &g,
        &mut st,
        vec![Step::RemoveMarker {
            marker: MarkerType::Poison,
        }],
    );
    assert_eq!(attack(&st, wuk), 4);
    place(&mut st, MarkerType::Venom, wuk, -1);
    goa2::engine::end_phase::end_phase_cleanup(&g, &mut st);
    assert_eq!(st.markers, [None; 3]);
}

/// Deslocamento em dupla (F11, This Way! do Hanu e o Pyro do Widget): a casa da âncora vale se
/// as duas chegadas e os dois caminhos estão livres; o parceiro anda o mesmo vetor, e anda
/// primeiro quando está no caminho da âncora.
#[test]
fn co_directional_drag_moves_both_by_the_same_vector() {
    let (g, mut st) = game(&["Arien", "Wasp"], &["Brogan", "Wuk"]);
    let (me, ally) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 6);
    st.place(me, line[0]);
    st.place(ally, line[1]);
    st.place(st.minions[0][0], line[5]);
    st.ctx.set(Key::VictimId, Val::Entity(me));
    st.ctx.set(Key::PushTarget, Val::Entity(ally));
    let valid = Filter::CoMoverValidHex {
        anchor_key: Key::VictimId,
        partner_key: Key::PushTarget,
        ignore_path_obstacles: false,
    }
    .bind(&g, &st);
    let ok = |t: u16| valid.check(&g, &st, Cand::Tile(t));
    assert!(ok(line[2]) && ok(line[3]));
    assert!(!ok(line[4]), "o parceiro cairia no lacaio");
    assert!(!ok(line[0]), "sem sair do lugar");
    st.ctx
        .set(Key::PushDest, Val::Hex(g.board.tile(line[3]).hex));
    run(
        &g,
        &mut st,
        vec![Step::CoDirectionalDrag {
            keys: [Key::VictimId, Key::PushTarget, Key::PushDest, Key::PullDest],
            ignore_path_obstacles: false,
            anchor_is_token: false,
        }],
    );
    assert_eq!(st.pos[me as usize], Some(line[3]));
    assert_eq!(st.pos[ally as usize], Some(line[4]));
}

/// O aborto numa reação de defesa primária descarta o trabalho de reação e deixa a batalha
/// resolver (`_clear_to_pending_combat`); com a batalha já resolvida (sem `ResolveCombat` na
/// pilha: o aborto é de uma ação depois do ataque, como o movimento forçado da Whisper), segue o
/// caminho comum do aborto.
#[test]
fn abort_during_a_primary_defense_keeps_only_the_pending_combat() {
    let flag = |key| Step::SetContextFlag {
        key,
        value: Val::Bool(true),
    };
    let abort = || {
        Step::Select(Box::new(SelectStep::unit(
            "Select nobody",
            Key::SjVictimA,
            vec![Filter::within(0)],
        )))
    };
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    st.ctx.set(Key::DefenseCardId, Val::Card(0));
    st.ctx.set(Key::IsPrimaryDefense, Val::Bool(true));
    run(
        &g,
        &mut st,
        vec![
            abort(),
            flag(Key::SjChoseRanged),
            Step::SetActor {
                actor: UnitRef::Key(Key::PreDefenseActor),
                save_key: Some(Key::Discard),
            },
            Step::ResolveCombat {
                damage: 1,
                target_key: Key::SjVictimB,
            },
            flag(Key::SjChoseAdjacent),
        ],
    );
    assert!(
        st.ctx.get(Key::SjChoseRanged).is_none(),
        "o trabalho de reação sai"
    );
    assert_eq!(
        st.ctx.get(Key::BlockSucceeded),
        Some(&Val::Bool(false)),
        "a batalha resolve"
    );
    assert!(
        st.ctx.truthy(Key::SjChoseAdjacent),
        "e o que vem depois dela segue"
    );

    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    st.ctx.set(Key::DefenseCardId, Val::Card(0));
    st.ctx.set(Key::IsPrimaryDefense, Val::Bool(true));
    run(&g, &mut st, vec![abort(), flag(Key::SjChoseRanged)]);
    assert!(st.ctx.get(Key::SjChoseRanged).is_none());
}

/// Cutter, A Fistful of Coins (`CheckSoloWinStep`): com 13 moedas o herói vence sozinho. O
/// vencedor individual não é time: o evento diz `winner_type` HERO e a sessão devolve o id do
/// herói.
#[test]
fn solo_win_ends_the_game_for_one_hero() {
    use goa2::domain::state::Phase;
    use goa2::domain::wire::{Events, event_json};
    use goa2::engine::session::{GameOptions, Session};
    let (g, mut st) = game(&["Cutter"], &["Brogan"]);
    st.events = Events::on();
    st.phase = Phase::Resolution;
    let me = st.hero_entity(0);
    st.ctx.set(Key::SelfHero, Val::Entity(me));
    let check = Step::CheckSoloWin {
        hero_key: Key::SelfHero,
        threshold: 13,
    };
    st.heroes[0].gold = 12;
    run(&g, &mut st, vec![check.clone()]);
    assert_eq!(st.phase, Phase::Resolution, "12 moedas não bastam");
    assert_eq!(st.individual_winner, None);
    st.heroes[0].gold = 13;
    run(&g, &mut st, vec![check]);
    assert_eq!(st.phase, Phase::GameOver);
    assert_eq!(st.individual_winner, Some(0));
    assert_eq!(st.winner, None, "não é vitória de time");
    let over = st.take_events();
    let json = event_json(&g, &st, over.last().unwrap());
    assert_eq!(json["event_type"], "GAME_OVER");
    assert_eq!(json["metadata"]["winner_type"], "HERO");
    assert_eq!(json["metadata"]["winner"], g.heroes[0].id.as_str());
    assert_eq!(json["metadata"]["condition"], "A_FISTFUL_OF_COINS");
    let session = Session::new(&g, &st, GameOptions::default());
    assert_eq!(session.winner(&st), Some(g.heroes[0].id.as_str()));
}

/// Cutter e Silverarrow: `CheckZoneChangeStep`, `ComputeDistanceStep` e `MoveTowardTargetStep`.
#[test]
fn zone_change_distance_and_move_toward_target() {
    let (g, mut st) = game(&["Cutter"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let hex = |t: u16| g.board.tile(t).hex;
    // Três casas livres: `a` e `c` na mesma zona, `b` noutra.
    let free: Vec<u16> = (0..g.board.tiles.len() as u16)
        .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .collect();
    let a = free[0];
    let zone = |t: u16| g.board.tile(t).zone;
    let b = *free.iter().find(|t| zone(**t) != zone(a)).unwrap();
    let c = *free
        .iter()
        .find(|t| **t != a && zone(**t) == zone(a))
        .unwrap();
    st.place(brogan, a);
    st.ctx.set(Key::PlankVictim, Val::Entity(brogan));
    let record = Step::RecordHex {
        unit: UnitRef::Key(Key::PlankVictim),
        output_key: Key::PlankBefore,
    };
    let check = Step::CheckZoneChange {
        unit_key: Key::PlankVictim,
        before_hex_key: Key::PlankBefore,
        output_key: Key::CrossedZone,
    };
    run(&g, &mut st, vec![record, check.clone()]);
    assert_eq!(st.ctx.get(Key::CrossedZone), Some(&Val::None));
    st.place(brogan, c);
    run(&g, &mut st, vec![check.clone()]);
    assert_eq!(st.ctx.get(Key::CrossedZone), Some(&Val::None), "mesma zona");
    st.place(brogan, b);
    run(&g, &mut st, vec![check]);
    assert_eq!(
        st.ctx.get(Key::CrossedZone),
        Some(&Val::Bool(true)),
        "zona diferente"
    );

    // Distância até a casa guardada, e até outra unidade; sem a casa, 0.
    let distance = |st: &mut State, hex_key: Option<Key>, other: UnitRef| {
        run(
            &g,
            st,
            vec![Step::ComputeDistance {
                unit: UnitRef::Key(Key::PlankVictim),
                other,
                hex_key,
                output_key: Key::PushDist,
            }],
        );
        st.ctx.get(Key::PushDist).cloned()
    };
    assert_eq!(
        distance(&mut st, Some(Key::PlankBefore), UnitRef::Actor),
        Some(Val::Int(hex(a).distance(hex(b)) as i64))
    );
    st.place(me, c);
    assert_eq!(
        distance(&mut st, None, UnitRef::Id(me)),
        Some(Val::Int(hex(b).distance(hex(c)) as i64))
    );
    assert_eq!(
        distance(&mut st, Some(Key::DragStartHex), UnitRef::Actor),
        Some(Val::Int(0))
    );

    // Anda em linha reta até a casa ao lado do alvo.
    let (g, mut st) = game(&["Cutter"], &["Brogan"]);
    let me = st.hero_entity(0);
    let line = free_line(&g, &st, 5);
    st.place(me, line[0]);
    st.ctx
        .set(Key::GrappleTarget, Val::Hex(g.board.tile(line[4]).hex));
    let toward = Step::MoveTowardTarget {
        target_hex_key: Key::GrappleTarget,
        unit: UnitRef::Actor,
    };
    run(&g, &mut st, vec![toward.clone()]);
    assert_eq!(st.pos[me as usize], Some(line[3]), "para ao lado do alvo");
    run(&g, &mut st, vec![toward]);
    assert_eq!(st.pos[me as usize], Some(line[3]), "já ao lado: não anda");
}

/// Swift e Cutter: `AdjacentToTerrainFilter`, `ClearLineOfSightFilter` e
/// `SameDirectionFromOriginFilter`.
#[test]
fn terrain_line_of_sight_and_direction_filters() {
    let (g, mut st) = game(&["Cutter"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let check = |st: &State, f: Filter, c: Cand| f.bind(&g, st).check(&g, st, c);

    // Ao lado de terreno: a borda do mapa conta como terreno.
    for t in 0..g.board.tiles.len() as u16 {
        let expected = g.board.neighbors[t as usize]
            .iter()
            .any(|n| n.is_none_or(|n| g.board.tile(n).terrain));
        let got = check(
            &st,
            Filter::AdjacentToTerrain { is_adjacent: true },
            Cand::Tile(t),
        );
        assert_eq!(got, expected, "casa {t}");
    }

    // Linha de visão limpa: a unidade no meio bloqueia.
    let line = free_line(&g, &st, 4);
    st.place(me, line[0]);
    let clear = |st: &State, to: u16| {
        check(
            st,
            Filter::ClearLineOfSight {
                blocked_by_units: true,
                blocked_by_terrain: true,
                blocked_by_obstacles: true,
                origin: UnitRef::Id(me),
            },
            Cand::Tile(to),
        )
    };
    assert!(clear(&st, line[3]));
    st.place(brogan, line[2]);
    assert!(!clear(&st, line[3]), "o herói no meio bloqueia");
    assert!(clear(&st, line[1]), "antes dele a linha segue limpa");

    // Mesma direção a partir da origem: a candidata na mesma reta que a casa escolhida.
    st.ctx
        .set(Key::ChargeOrigin, Val::Hex(g.board.tile(line[0]).hex));
    st.ctx
        .set(Key::ChargeDest, Val::Hex(g.board.tile(line[1]).hex));
    let same = |st: &State, to: u16| {
        check(
            st,
            Filter::SameDirectionFromOrigin {
                origin: UnitRef::Actor,
                origin_hex_key: Some(Key::ChargeOrigin),
                reference_key: Key::ChargeDest,
            },
            Cand::Tile(to),
        )
    };
    assert!(same(&st, line[3]));
    let off = g.board.neighbors[line[0] as usize]
        .iter()
        .flatten()
        .copied()
        .find(|n| *n != line[1])
        .unwrap();
    assert!(!same(&st, off), "outra direção");
}

/// Swift (`MINION_DEFEAT_BOUNTY`): o herói protegido ganha 1 moeda por lacaio inimigo derrotado
/// no raio, até o `max_value`.
#[test]
fn minion_defeat_bounty_pays_the_beneficiary_in_radius() {
    // As moedas que cada derrota rende a Swift, sem e com o efeito (o lacaio já paga o seu).
    let gains = |bounty: bool| {
        let (g, mut st) = game(&["Swift"], &["Brogan"]);
        let me = st.hero_entity(0);
        let enemy_minions: Vec<EntityId> = (0..st.entities.len() as EntityId)
            .filter(|e| {
                st.pos[*e as usize].is_some()
                    && matches!(st.entities[*e as usize].kind, EntityKind::Minion { .. })
                    && st.team_of(&g, *e) != st.team_of(&g, me)
            })
            .collect();
        assert!(enemy_minions.len() >= 3);
        if bounty {
            let scope = EffectScope {
                shape: Shape::Radius,
                range: 100,
                origin: Some(me),
                affects: AffectsFilter::AllUnits,
            };
            let effect = ActiveEffect {
                source: me,
                is_active: true,
                max_value: Some(2),
                ..ActiveEffect::new(
                    EffectType::MinionDefeatBounty,
                    scope,
                    DurationType::NextTurn,
                )
            };
            create_effect(&g, &mut st, effect);
            // Vale no turno seguinte ao da carta.
            st.turn += 1;
        }
        enemy_minions
            .iter()
            .take(3)
            .map(|m| {
                let before = st.heroes[0].gold;
                run(&g, &mut st, vec![Step::defeat(*m, Some(me))]);
                st.heroes[0].gold - before
            })
            .collect::<Vec<_>>()
    };
    let (plain, with) = (gains(false), gains(true));
    assert_eq!(
        with,
        [plain[0] + 1, plain[1] + 1, plain[2]],
        "1 moeda a mais nas duas primeiras derrotas, nenhuma depois do teto"
    );
}

/// `ChooseCardColorStep` (F6): o jogador da chave nomeia uma das cinco cores (a roxa da ultimate
/// fica de fora), e a resposta em texto (`"GOLD"`) vira a cor. Nenhum herói do lote 6 usa o passo.
#[test]
fn choose_card_color_asks_the_five_colors_of_the_named_player() {
    use goa2::data::Color;
    use goa2::engine::Player;
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    let ask = |player_key| Step::ChooseCardColor {
        output_key: Key::TkColor,
        player_key,
        prompt: "Name a color",
    };
    run(&g, &mut st, vec![ask(Some(Key::VictimId))]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.kind, ReqKind::SelectOption);
    assert_eq!(request.player, Player::Hero(1));
    let five: Vec<Sel> = Color::NAMEABLE.iter().map(|c| Sel::Color(*c)).collect();
    assert_eq!(request.options, five);
    let gold = goa2::engine::session::selection_from_json(&g, &st, 1, &serde_json::json!("GOLD"));
    assert_eq!(gold, Some(Sel::Color(Color::Gold)));
    submit_input(&mut st, Sel::Color(Color::Gold)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(st.ctx.get(Key::TkColor), Some(&Val::Color(Color::Gold)));

    // Sem a chave, quem age responde.
    st.ctx.remove(Key::TkColor);
    run(&g, &mut st, vec![ask(None)]);
    assert_eq!(st.request.as_ref().unwrap().player, Player::Hero(0));
}

/// `StealCoinsStep` (F6): quem age leva só o que a vítima tem, o número da chave vale no lugar do
/// fixo, e a chave de saída só recebe `True` se alguma moeda saiu.
#[test]
fn steal_coins_takes_only_what_the_victim_has() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    let steal = |amount, amount_key| Step::StealCoins {
        victim_key: Key::VictimId,
        amount,
        amount_key,
        output_key: Some(Key::StoleCoins),
    };
    st.heroes[0].gold = 0;
    st.heroes[1].gold = 1;
    run(&g, &mut st, vec![steal(2, None)]);
    assert_eq!((st.heroes[0].gold, st.heroes[1].gold), (1, 0));
    assert_eq!(st.ctx.get(Key::StoleCoins), Some(&Val::Bool(true)));
    st.ctx.remove(Key::StoleCoins);
    run(&g, &mut st, vec![steal(2, None)]);
    assert!(
        st.ctx.get(Key::StoleCoins).is_none(),
        "sem moedas, nada sai"
    );
    st.heroes[1].gold = 5;
    st.ctx.set(Key::StealAmount, Val::Int(2));
    run(&g, &mut st, vec![steal(1, Some(Key::StealAmount))]);
    assert_eq!((st.heroes[0].gold, st.heroes[1].gold), (3, 3));
}

/// `SwapCardStep` (F6): as duas cartas trocam de lugar, de estado e de face (a carta da chave com
/// a alvo); trocar uma carta com ela mesma, ou com uma que não é do herói, não faz nada.
#[test]
fn swap_card_exchanges_places_state_and_face() {
    use goa2::data::CardState;
    use goa2::engine::CardRef;
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let (x, y) = (st.heroes[0].hand[0], st.heroes[0].hand[1]);
    let hand_state = st.cards[x as usize].state;
    st.heroes[0].hand.remove(1);
    st.heroes[0].discard = vec![y];
    st.cards[y as usize].state = CardState::Discard;
    st.cards[y as usize].facedown = true;
    st.ctx.set(Key::TkSwapCard, Val::Card(x));
    let swap = |target| Step::SwapCard {
        target,
        source_key: Some(Key::TkSwapCard),
        hero_key: None,
    };
    run(&g, &mut st, vec![swap(CardRef::Id(y))]);
    assert_eq!(st.heroes[0].hand[0], y);
    assert_eq!(st.heroes[0].discard, vec![x]);
    let (cx, cy) = (st.cards[x as usize], st.cards[y as usize]);
    assert_eq!((cx.state, cx.facedown), (CardState::Discard, true));
    assert_eq!((cy.state, cy.facedown), (hand_state, false));
    let before = (st.heroes[0].hand.clone(), st.heroes[0].discard.clone());
    st.ctx.set(Key::TkSwapCard, Val::Card(y));
    run(&g, &mut st, vec![swap(CardRef::Id(y))]);
    let other = g.heroes[1].deck.start;
    run(&g, &mut st, vec![swap(CardRef::Id(other))]);
    let after = (st.heroes[0].hand.clone(), st.heroes[0].discard.clone());
    assert_eq!(before, after);
}

/// `SwapWithDeckCardStep` (F6): a carta do baralho ocupa o lugar exato da carta em jogo, que volta
/// ao baralho. `CountCardsStep` e `CardsInContainerFilter` contam o baralho como a lista mestra do
/// herói, e `exclude_facedown` tira as viradas para baixo.
#[test]
fn deck_swap_and_deck_counts() {
    use goa2::data::CardState;
    use goa2::engine::CardRef;
    use goa2::engine::steps::CardContainer;
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let me = st.hero_entity(0);
    let deck = g.heroes[0].deck.clone();
    let master = deck.len();
    let x = st.heroes[0].hand[0];
    let incoming = deck
        .clone()
        .find(|c| st.cards[*c as usize].state == CardState::Deck)
        .unwrap();
    st.ctx.set(Key::DeckSwapCard, Val::Card(incoming));
    run(
        &g,
        &mut st,
        vec![
            Step::SwapWithDeckCard {
                hero: UnitRef::Actor,
                outgoing: CardRef::Id(x),
                incoming_key: Key::DeckSwapCard,
                facedown_if_from_discard_or_resolved: false,
            },
            Step::CountCards {
                hero: UnitRef::Actor,
                card_container: CardContainer::Deck,
                output_key: Key::TkAllyDiscardCount,
            },
        ],
    );
    assert_eq!(st.heroes[0].hand[0], incoming);
    assert_eq!(st.cards[x as usize].state, CardState::Deck);
    assert_eq!(st.cards[incoming as usize].state, CardState::Hand);
    assert_eq!(
        st.ctx.get(Key::TkAllyDiscardCount),
        Some(&Val::Int(master as i64))
    );
    // No começo, parte do baralho já está virada para baixo (as cartas ainda fechadas).
    let visible = |st: &State| {
        deck.clone()
            .filter(|c| !st.cards[*c as usize].facedown)
            .count()
    };
    let at_least_visible = Filter::CardsInContainer {
        container: CardContainer::Deck,
        min_cards: Some(visible(&st) as u8),
        max_cards: None,
        exclude_facedown: true,
    };
    assert!(visible(&st) < master);
    assert!(
        at_least_visible
            .bind(&g, &st)
            .check(&g, &st, Cand::Entity(me))
    );
    st.cards[x as usize].facedown = true;
    assert!(
        !at_least_visible
            .bind(&g, &st)
            .check(&g, &st, Cand::Entity(me))
    );
}

/// `ForceDiscardByColorStep` (F6): a vítima escolhe entre as cartas da cor (a da chave ou a fixa);
/// sem carta da cor, o passo não pergunta nada.
#[test]
fn force_discard_by_color_asks_only_for_cards_of_that_color() {
    use goa2::engine::Player;
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let hand = st.heroes[0].hand.clone();
    let color = g.cards[hand[0] as usize].color.unwrap();
    let me = st.hero_entity(0);
    st.ctx.set(Key::VictimId, Val::Entity(me));
    st.ctx.set(Key::TkColor, Val::Color(color));
    let step = || Step::ForceDiscardByColor {
        victim_key: Key::VictimId,
        color: None,
        color_key: Some(Key::TkColor),
        output_key: Key::TkColorCard,
    };
    run(&g, &mut st, vec![step()]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.player, Player::Hero(0));
    let of_color: Vec<Sel> = hand
        .iter()
        .filter(|c| g.cards[**c as usize].color == Some(color))
        .map(|c| Sel::Card(*c))
        .collect();
    assert_eq!(request.options, of_color);
    submit_input(&mut st, of_color[0]).unwrap();
    process_stack(&g, &mut st);
    let Sel::Card(chosen) = of_color[0] else {
        panic!()
    };
    assert!(!st.heroes[0].hand.contains(&chosen) && st.heroes[0].discard.contains(&chosen));
    st.heroes[0]
        .hand
        .retain(|c| g.cards[*c as usize].color != Some(color));
    run(&g, &mut st, vec![step()]);
    assert!(st.request.is_none(), "sem carta da cor, nada a descartar");
}

/// `ValidateRepeatStep` (F6): a regra de repetir da ação, combinada com o valor da chave.
#[test]
fn validate_repeat_combines_the_repeat_rule_with_a_flag() {
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let validate = |and_with_key| Step::ValidateRepeat {
        and_with_key,
        output_key: Key::WndyCanRepeat,
    };
    run(&g, &mut st, vec![validate(None)]);
    assert_eq!(st.ctx.get(Key::WndyCanRepeat), Some(&Val::Bool(true)));
    run(&g, &mut st, vec![validate(Some(Key::GuessWrong))]);
    assert_eq!(st.ctx.get(Key::WndyCanRepeat), Some(&Val::Bool(false)));
    st.ctx.set(Key::GuessWrong, Val::Bool(true));
    run(&g, &mut st, vec![validate(Some(Key::GuessWrong))]);
    assert_eq!(st.ctx.get(Key::WndyCanRepeat), Some(&Val::Bool(true)));
    // Uma ação repetida não se repete.
    st.ctx.set(Key::RepeatedAction, Val::Bool(true));
    run(&g, &mut st, vec![validate(Some(Key::GuessWrong))]);
    assert_eq!(st.ctx.get(Key::WndyCanRepeat), Some(&Val::Bool(false)));
}

/// O palpite do Bain (F6): `GuessCardColorStep` pergunta a quem age as cores que podem estar na
/// mão do alvo, e `RevealAndResolveGuessStep` revela, guarda o resultado, registra a tentativa no
/// palpite público e marca a fronteira do desfazer (`rollback_reanchor_pending`), como no Python.
#[test]
fn guess_card_color_and_reveal_mark_the_undo_boundary() {
    use goa2::data::Color;
    use goa2::engine::Player;
    use goa2::engine::steps::selection::{GuessCardColor, RevealAndResolveGuess};
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    let card = st.heroes[1].hand[0];
    let actual = g.cards[card as usize].color.unwrap();
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    st.ctx.set(Key::ChosenCard, Val::Card(card));
    let guess = || {
        vec![
            Step::GuessCardColor(GuessCardColor {
                output_key: Key::GuessedColor,
                victim_key: Some(Key::VictimId),
                card_key: Some(Key::ChosenCard),
                attempt: 1,
                announced: false,
            }),
            Step::RevealAndResolveGuess(RevealAndResolveGuess {
                card_key: Key::ChosenCard,
                guess_key: Key::GuessedColor,
                victim_key: Key::VictimId,
                correct_key: Key::GuessCorrect,
                wrong_key: Key::GuessWrong,
                attempt: 1,
            }),
        ]
    };
    run(&g, &mut st, guess());
    let request = st.request.clone().unwrap();
    assert_eq!(request.player, Player::Hero(0), "quem age palpita");
    assert!(request.options.contains(&Sel::Color(actual)));
    assert!(
        request
            .options
            .iter()
            .all(|o| matches!(o, Sel::Color(c) if *c != Color::Purple)),
        "só cores de carta nomeáveis"
    );
    // Só o fato de a carta ter sido posta para o palpite é público; a cor ainda não.
    let announced = st.card_guess.as_ref().unwrap();
    assert_eq!(announced.attempts.len(), 1);
    assert_eq!(announced.attempts[0].actual, None);
    assert!(!st.ctx.truthy(Key::RollbackReanchorPending));

    submit_input(&mut st, Sel::Color(actual)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(st.ctx.get(Key::GuessCorrect), Some(&Val::Bool(true)));
    assert_eq!(st.ctx.get(Key::GuessWrong), Some(&Val::None));
    assert!(
        st.ctx.truthy(Key::RollbackReanchorPending),
        "a revelação vaza a mão"
    );
    let attempt = st.card_guess.as_ref().unwrap().attempts[0];
    assert_eq!(
        (attempt.guessed, attempt.actual, attempt.correct),
        (Some(actual), Some(actual), Some(true))
    );

    // Errar: as chaves trocam, e uma tentativa 1 nova recomeça o palpite.
    let wrong = Color::NAMEABLE.into_iter().find(|c| *c != actual).unwrap();
    st.ctx.remove(Key::RollbackReanchorPending);
    run(&g, &mut st, guess());
    submit_input(&mut st, Sel::Color(wrong)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.ctx.get(Key::GuessCorrect), Some(&Val::None));
    assert_eq!(st.ctx.get(Key::GuessWrong), Some(&Val::Bool(true)));
    assert!(st.ctx.truthy(Key::RollbackReanchorPending));
    let guess = st.card_guess.as_ref().unwrap();
    assert_eq!(guess.attempts.len(), 1);
    assert_eq!(guess.attempts[0].correct, Some(false));
}

/// Tigerclaw, Cloak and Daggers (`get_passive_steps`): repetir o ataque básico de uma carta com
/// efeito (a `blink_strike`) refaz os passos dela e proíbe o alvo do último combate na seleção e
/// no ataque; sem o efeito (ataque secundário), o ataque comum leva a mesma proibição; a ação
/// repetida não se repete. Nenhuma partida gravada repete a `blink_strike` ou a
/// `blend_into_shadows` (ver "Não coberto" em `docs/construcao.md`).
#[test]
fn cloak_and_daggers_repeats_the_basic_attack_without_the_last_target() {
    use goa2::data::Trigger;
    use goa2::engine::Frame;
    let (g, mut st) = game(&["Tigerclaw"], &["Brogan"]);
    st.heroes[0].level = 8;
    let card_of = |id: &str| {
        g.heroes[0]
            .deck
            .clone()
            .find(|c| g.cards[*c as usize].effect_id == id)
            .unwrap()
    };
    let (blink, blend) = (card_of("blink_strike"), card_of("blend_into_shadows"));
    let ultimate = g.heroes[0].ultimate.unwrap();
    let passive = |st: &State| {
        goa2::effects::get_passive_steps(&g, st, 0, ultimate, Trigger::AfterBasicAction)
    };
    let excludes_last_target = |f: &Filter| {
        matches!(f, Filter::ExcludeIdentity { exclude_self: false, exclude_keys }
            if exclude_keys == &[Key::LastCombatTarget])
    };
    let attacks = |steps: &[Frame]| {
        steps
            .iter()
            .filter(|f| matches!(&f.step, Step::AttackSequence(a) if a.target_filters.iter().any(excludes_last_target)))
            .count()
    };

    st.ctx
        .set(Key::BasicActionType, Val::Action(Action::Attack));
    st.ctx.set(Key::BasicActionValue, Val::Int(4));
    st.ctx.set(Key::BasicActionRange, Val::Int(1));
    st.heroes[0].current = Some(blink);
    st.ctx.set(Key::BasicActionEffectId, Val::Card(blink));
    let rebuilt = passive(&st);
    assert!(matches!(rebuilt[0].step, Step::CheckLanePush));
    let selects = rebuilt
        .iter()
        .any(|f| matches!(&f.step, Step::Select(s) if s.filters.iter().any(excludes_last_target)));
    assert!(
        selects,
        "a seleção do alvo da piscada também exclui o último alvo"
    );
    assert_eq!(
        attacks(&rebuilt),
        0,
        "o ataque da piscada já tem o alvo guardado"
    );

    st.ctx.remove(Key::BasicActionEffectId);
    let plain = passive(&st);
    assert_eq!(plain.len(), 2);
    assert_eq!(attacks(&plain), 1);

    // Perícia básica com efeito (a `blend_into_shadows`): os passos dela, sem filtro novo.
    st.ctx.set(Key::BasicActionType, Val::Action(Action::Skill));
    st.heroes[0].current = Some(blend);
    st.ctx.set(Key::BasicActionEffectId, Val::Card(blend));
    assert!(passive(&st).len() > 2);

    // Uma ação já repetida não se repete.
    st.ctx.set(Key::RepeatedAction, Val::Bool(true));
    assert!(passive(&st).is_empty());
}

/// A carta do herói `hero` pelo id do efeito.
fn card_by_effect(g: &Game, hero: usize, id: &str) -> u16 {
    g.heroes[hero]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].effect_id == id)
        .unwrap()
}

/// Dodger, Enfeeblement: REPEAT_PREVENTION no escopo (heróis inimigos no raio da carta) proíbe
/// `can_repeat_action`; quem está fora do raio, e a ação já repetida, seguem a regra comum.
#[test]
fn repeat_prevention_blocks_the_enemy_heroes_in_scope() {
    use goa2::engine::steps::utility::can_repeat_action;
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    let (dodger, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 8);
    st.place(dodger, line[0]);
    st.place(brogan, line[1]);
    assert!(can_repeat_action(&g, &st, brogan), "sem o efeito");
    let card = card_by_effect(&g, 0, "enfeeblement");
    let steps = goa2::effects::get_steps(&g, &st, 0, card);
    run(&g, &mut st, steps.into_iter().map(|f| f.step).collect());
    assert!(
        st.active_effects
            .iter()
            .any(|e| e.effect_type == EffectType::RepeatPrevention)
    );
    assert!(!can_repeat_action(&g, &st, brogan), "no raio do efeito");
    assert!(
        can_repeat_action(&g, &st, dodger),
        "o efeito é contra inimigos"
    );
    st.remove(brogan);
    st.place(brogan, line[7]);
    assert!(can_repeat_action(&g, &st, brogan), "fora do raio");
    st.remove(brogan);
    st.place(brogan, line[1]);
    st.ctx.set(Key::RepeatedAction, Val::Bool(true));
    assert!(
        !can_repeat_action(&g, &st, dodger),
        "ação repetida não se repete"
    );
}

/// Dodger, Darkest Ritual: `GainItemStep` soma o bônus ao item do atributo (na ordem em que o
/// atributo entrou) e conta no cálculo do valor.
#[test]
fn gain_item_stacks_by_stat_and_counts_in_the_computed_value() {
    use goa2::domain::wire::{Events, event_json};
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    st.events = Events::on();
    let me = st.hero_entity(0);
    st.ctx.set(Key::SelfHero, Val::Entity(me));
    let gain = |stat| Step::GainItem {
        hero_key: Key::SelfHero,
        stat,
        amount: 1,
    };
    run(
        &g,
        &mut st,
        vec![gain(Stat::Attack), gain(Stat::Defense), gain(Stat::Attack)],
    );
    assert_eq!(
        st.heroes[0].items,
        vec![(Stat::Attack, 2), (Stat::Defense, 1)]
    );
    assert_eq!(
        goa2::engine::rules::computed_stat(&g, &st, me, Stat::Attack, 3),
        5
    );
    let events = st.take_events();
    assert_eq!(events.len(), 3);
    let json = event_json(&g, &st, &events[0]);
    assert_eq!(json["event_type"], "ITEM_GAINED");
    assert_eq!(json["metadata"]["stat_type"], "ATTACK");
    assert_eq!(json["metadata"]["amount"], 1);
}

/// `RespawnMinionAtHexStep` com `lane_bound` (Necromancy do Dodger): a casa vem primeiro e o
/// lacaio sai da reserva da faixa dela (com mais de um tipo possível, o passo pergunta qual).
/// No modo antigo (`unit_key`) o lacaio já está escolhido e só a casa é perguntada.
#[test]
fn respawn_minion_at_hex_places_the_minion_in_both_modes() {
    use goa2::domain::board::Team;
    use goa2::engine::end_phase::RespawnMinionAtHex;
    let filters = || {
        vec![
            Filter::SpawnPointTeam { friendly: true },
            Filter::BattleZone,
            Filter::empty(),
        ]
    };
    let on_board = |st: &State| {
        st.minions[0]
            .iter()
            .filter(|m| st.pos[**m as usize].is_some())
            .count()
    };
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    for m in st.minions[0].clone() {
        if st.pos[m as usize].is_some() {
            st.remove(m);
        }
    }
    assert_eq!(on_board(&st), 0);
    run(
        &g,
        &mut st,
        vec![RespawnMinionAtHex::lane_bound(Team::Red, filters()).into()],
    );
    let request = st.request.clone().expect("pergunta a casa");
    assert_eq!(request.kind, ReqKind::SelectHex);
    assert!(!request.options.is_empty());
    let first = request.options[0];
    submit_input(&mut st, first).unwrap();
    process_stack(&g, &mut st);
    // Mais de um tipo de lacaio na reserva da faixa: o passo pergunta qual.
    if let Some(ask) = st.request.clone() {
        assert_eq!(ask.kind, ReqKind::SelectOption);
        assert!(ask.options.len() > 1);
        submit_input(&mut st, ask.options[0]).unwrap();
        process_stack(&g, &mut st);
    }
    assert!(st.request.is_none());
    assert_eq!(on_board(&st), 1);
    let Sel::Hex(hex) = first else { panic!("casa") };
    let tile = g.board.tile_at(hex).unwrap();
    assert!(st.occupant[tile as usize].is_some_and(|m| st.minions[0].contains(&m)));

    // Modo antigo: o lacaio vem do contexto.
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    let minion = st.minions[0][0];
    st.remove(minion);
    st.ctx.set(Key::VictimId, Val::Entity(minion));
    let legacy = RespawnMinionAtHex {
        team: Team::Red,
        unit_key: Some(Key::VictimId),
        lane_bound: false,
        hex_filters: filters(),
    };
    run(&g, &mut st, vec![legacy.into()]);
    let request = st.request.clone().expect("pergunta a casa");
    assert_eq!(request.kind, ReqKind::SelectHex);
    submit_input(&mut st, request.options[0]).unwrap();
    process_stack(&g, &mut st);
    assert!(st.pos[minion as usize].is_some());
}

/// Dodger, Weakness: AREA_STAT_MODIFIER de −4 de ataque nos heróis inimigos no raio, só neste
/// turno; e a defesa Shield of Decay: +2 só com 2 pontos de nascimento vazios no raio (a Tide
/// of Darkness, a ultimate, faz toda casa livre contar).
#[test]
fn dodger_area_modifier_and_spawn_point_defense() {
    let (g, mut st) = game(&["Dodger"], &["Brogan"]);
    let (dodger, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 12);
    st.place(dodger, line[0]);
    st.place(brogan, line[1]);
    let weakness = card_by_effect(&g, 0, "weakness");
    let steps = goa2::effects::get_steps(&g, &st, 0, weakness);
    run(&g, &mut st, steps.into_iter().map(|f| f.step).collect());
    let attack =
        |st: &State, unit| goa2::engine::rules::computed_stat(&g, st, unit, Stat::Attack, 5);
    assert_eq!(attack(&st, brogan), 1);
    assert_eq!(attack(&st, dodger), 5);
    st.remove(brogan);
    st.place(brogan, line[11]);
    assert_eq!(attack(&st, brogan), 5, "fora do raio");

    // Shield of Decay: algumas casas dão o bônus e outras não; com a Tide, todas as livres.
    let shield = card_by_effect(&g, 0, "shield_of_decay");
    let bonus = |st: &State| {
        let steps = goa2::effects::get_defense_steps(&g, st, 0, shield);
        match steps.as_slice() {
            [] => 0,
            [f] => match &f.step {
                Step::SetContextFlag {
                    key: Key::DefenseBonus,
                    value: Val::Int(n),
                } => *n,
                other => panic!("passo inesperado {other:?}"),
            },
            _ => panic!("mais de um passo"),
        }
    };
    let free_tiles = |st: &State| -> Vec<u16> {
        (0..g.board.tiles.len() as u16)
            .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
            .collect()
    };
    // Com os lacaios no tabuleiro os nascimentos estão ocupados: manda todos para a reserva.
    for m in st.minions.iter().flatten().copied().collect::<Vec<_>>() {
        if st.pos[m as usize].is_some() {
            st.remove(m);
        }
    }
    let mut seen = [false; 2];
    for t in free_tiles(&st) {
        st.remove(dodger);
        st.place(dodger, t);
        match bonus(&st) {
            0 => seen[0] = true,
            2 => seen[1] = true,
            n => panic!("bônus {n}"),
        }
    }
    assert_eq!(
        seen,
        [true, true],
        "há casas com e sem os 2 nascimentos vazios no raio"
    );
    st.heroes[0].level = 8;
    for t in free_tiles(&st) {
        st.remove(dodger);
        st.place(dodger, t);
        assert!(goa2::engine::filters::hex::has_tide_of_darkness(&g, &st, 0));
        assert_eq!(
            bonus(&st),
            2,
            "com a Tide of Darkness toda casa livre conta"
        );
    }
}

/// Widget, Drag Off: o Pyro (uma ficha) é a âncora do `CoDirectionalDrag` e o inimigo ao lado
/// dele anda o mesmo vetor; quem está no caminho da âncora anda primeiro. O filtro de destino
/// (`CoMoverValidHex`) vale para a ficha como para a unidade.
#[test]
fn co_directional_drag_with_a_token_anchor_moves_the_enemy_with_it() {
    use goa2::engine::steps::markers::PlaceToken;
    let (g, mut st) = game(&["Widget"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 6);
    st.place(me, line[5]);
    st.place(brogan, line[1]);
    st.ctx
        .set(Key::PyroPlaceHex, Val::Hex(g.board.tile(line[0]).hex));
    let place = PlaceToken {
        output_key: Some(Key::DragPyroId),
        ..PlaceToken::new(goa2::domain::state::TokenType::Pyro, Key::PyroPlaceHex)
    };
    run(&g, &mut st, vec![place.into()]);
    let Some(Val::Entity(pyro)) = st.ctx.get(Key::DragPyroId).cloned() else {
        panic!("sem Pyro")
    };
    assert_eq!(st.pos[pyro as usize], Some(line[0]));
    st.ctx.set(Key::DragEnemyId, Val::Entity(brogan));
    let valid = Filter::CoMoverValidHex {
        anchor_key: Key::DragPyroId,
        partner_key: Key::DragEnemyId,
        ignore_path_obstacles: false,
    }
    .bind(&g, &st);
    let ok = |t: u16| valid.check(&g, &st, Cand::Tile(t));
    assert!(
        ok(line[2]),
        "o parceiro anda junto, para a casa livre depois"
    );
    assert!(!ok(line[0]), "sem sair do lugar");
    st.ctx
        .set(Key::DragPyroDest, Val::Hex(g.board.tile(line[2]).hex));
    run(
        &g,
        &mut st,
        vec![Step::CoDirectionalDrag {
            keys: [
                Key::DragPyroId,
                Key::DragEnemyId,
                Key::DragPyroDest,
                Key::CoDragPartnerDest,
            ],
            ignore_path_obstacles: false,
            anchor_is_token: true,
        }],
    );
    assert_eq!(st.pos[pyro as usize], Some(line[2]), "a ficha chegou");
    assert_eq!(
        st.pos[brogan as usize],
        Some(line[3]),
        "o inimigo andou o mesmo vetor"
    );
}

/// `InStraightLineFilter(origin_key=...)` (as respirações do Widget): a origem é a unidade do
/// contexto, não quem age. `allowed_card_ids` do `SelectStep` (`Filter::CardIn`): só as cartas da
/// lista, e nenhum candidato que não seja carta.
#[test]
fn in_straight_line_from_a_context_unit_and_the_allowed_cards_filter() {
    let (g, mut st) = game(&["Widget"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 4);
    st.place(me, line[0]);
    st.place(brogan, line[3]);
    // Um herói fora da reta de quem age, mas na reta da unidade guardada no contexto.
    let hex = |t: u16| g.board.tile(t).hex;
    let off_line = (0..g.board.tiles.len() as u16)
        .find(|t| {
            st.occupant[*t as usize].is_none()
                && !g.board.tile(*t).terrain
                && hex(line[0]).is_straight_line(hex(*t)) != hex(line[3]).is_straight_line(hex(*t))
        })
        .unwrap();
    st.ctx.set(Key::PyroBreathId, Val::Entity(brogan));
    let from_key = Filter::InStraightLineFrom {
        origin_key: Key::PyroBreathId,
    }
    .bind(&g, &st);
    let from_actor = Filter::InStraightLine { origin: None }.bind(&g, &st);
    let (a, k) = (
        from_actor.check(&g, &st, Cand::Tile(off_line)),
        from_key.check(&g, &st, Cand::Tile(off_line)),
    );
    assert_ne!(
        a, k,
        "origens diferentes dão respostas diferentes nessa casa"
    );
    assert_eq!(a, hex(line[0]).is_straight_line(hex(off_line)));
    assert_eq!(k, hex(line[3]).is_straight_line(hex(off_line)));
    // Sem valor na chave, quem age.
    st.ctx.remove(Key::PyroBreathId);
    let fallback = Filter::InStraightLineFrom {
        origin_key: Key::PyroBreathId,
    }
    .bind(&g, &st);
    assert_eq!(fallback.check(&g, &st, Cand::Tile(off_line)), a);

    let allowed = Filter::CardIn(vec![3, 5].into()).bind(&g, &st);
    assert!(allowed.check(&g, &st, Cand::Card(3)));
    assert!(!allowed.check(&g, &st, Cand::Card(4)));
    assert!(!allowed.check(&g, &st, Cand::Entity(me)));
}

/// Widget, Dragon Knight (`should_offer_passive`): só se oferece com uma carta de habilidade
/// resolvida, virada para cima, que o herói pode fazer (o `can_perform_card_primary` do Python).
#[test]
fn dragon_knight_is_offered_only_with_a_performable_faceup_skill_card() {
    use goa2::data::{CardState, Trigger};
    let (g, mut st) = game(&["Widget"], &["Brogan"]);
    st.heroes[0].level = 8;
    let me = st.hero_entity(0);
    let board = free_line(&g, &st, 1);
    st.place(me, board[0]);
    let ultimate = g.heroes[0].ultimate.unwrap();
    let offered = |st: &State| {
        goa2::effects::should_offer_passive(&g, st, 0, ultimate, Trigger::AfterMovement)
    };
    assert!(!offered(&st), "sem carta jogada");
    let skill = g.heroes[0]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].primary_action == Some(Action::Skill))
        .unwrap();
    st.heroes[0].played = vec![Some(skill)];
    st.cards[skill as usize].state = CardState::Resolved;
    st.cards[skill as usize].facedown = false;
    assert!(offered(&st), "habilidade resolvida e virada para cima");
    st.cards[skill as usize].facedown = true;
    assert!(!offered(&st), "virada para baixo perdeu a ação");
    // O que a passiva monta: a escolha da carta (só as da lista) e a ação aninhada.
    st.cards[skill as usize].facedown = false;
    let steps = goa2::effects::get_passive_steps(&g, &st, 0, ultimate, Trigger::AfterMovement);
    assert!(matches!(&steps[0].step, Step::Select(s)
        if s.filters.iter().any(|f| matches!(f, Filter::CardIn(l) if l.as_ref() == [skill]))));
    assert!(matches!(&steps[1].step, Step::PerformPrimaryAction { .. }));
    // Outro gatilho não monta nada.
    assert!(
        goa2::effects::get_passive_steps(&g, &st, 0, ultimate, Trigger::AfterAttack).is_empty()
    );
}

/// Empilha os passos montados da carta (com `optional` e `active_if`) e roda até o primeiro
/// pedido.
fn run_frames(game: &Game, st: &mut State, frames: Vec<goa2::engine::Frame>) {
    st.stack.extend(frames.into_iter().rev());
    process_stack(game, st);
}

/// Responde cada pedido com a primeira opção e devolve os textos dos pedidos, na ordem.
fn answer_first_each(game: &Game, st: &mut State) -> Vec<String> {
    let mut prompts = Vec::new();
    while let Some(request) = st.request.clone() {
        prompts.push(request.prompt.render(game, st, &request.options));
        submit_input(st, request.options[0]).unwrap();
        process_stack(game, st);
    }
    prompts
}

/// Mrak, Rolling Stone e Strolling Stone: `MaxEmptySpacesInLineFilter` conta só as casas vazias do
/// meio da reta, no mapa; obstáculo atravessado, partida e chegada não gastam o limite.
#[test]
fn max_empty_spaces_in_line_counts_only_the_empty_interior() {
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 5);
    st.place(me, line[0]);
    let passes = |st: &State, to: u16, max_empty: u8| {
        Filter::MaxEmptySpacesInLine {
            origin: UnitRef::Id(me),
            max_empty,
        }
        .bind(&g, st)
        .check(&g, st, Cand::Tile(to))
    };
    // Duas casas vazias no meio (line[1] e line[2]) até line[3].
    assert!(!passes(&st, line[3], 1));
    assert!(passes(&st, line[3], 2));
    // A chegada não conta: line[1] não tem nada no meio.
    assert!(passes(&st, line[1], 0));
    // Um obstáculo no meio (o Brogan) não gasta o limite.
    st.place(brogan, line[1]);
    assert!(passes(&st, line[3], 1));
    assert!(!passes(&st, line[4], 1), "line[2] e line[3] são vazias");
    // Fora de linha reta, nada passa.
    let hex = |t: u16| g.board.tile(t).hex;
    let bent = (0..g.board.tiles.len() as u16)
        .find(|t| !hex(line[0]).is_straight_line(hex(*t)))
        .unwrap();
    assert!(!passes(&st, bent, 9));
}

/// Mrak, Stone Grip: `FarthestEmptyAdjacentFilter` deixa passar só a casa vazia ao lado do alvo
/// mais longe de quem age (empate passa todo); as casas já escolhidas do lote contam como
/// ocupadas e a próxima mais longe passa a valer.
#[test]
fn farthest_empty_adjacent_follows_the_chosen_hexes_of_the_batch() {
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 4);
    st.place(me, line[0]);
    st.place(brogan, line[2]);
    st.ctx.set(Key::GripHero, Val::Entity(brogan));
    let hex = |t: u16| g.board.tile(t).hex;
    let distance = |t: u16| hex(line[0]).distance(hex(t));
    let empty_neighbors: Vec<u16> = g.board.neighbors[line[2] as usize]
        .iter()
        .flatten()
        .copied()
        .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .collect();
    let passing = |st: &State, occupied: &'static [Key]| -> Vec<u16> {
        let f = Filter::FarthestEmptyAdjacent {
            origin: UnitRef::Actor,
            anchor_key: Key::GripHero,
            occupied,
        }
        .bind(&g, st);
        (0..g.board.tiles.len() as u16)
            .filter(|t| f.check(&g, st, Cand::Tile(*t)))
            .collect()
    };
    let farthest = empty_neighbors.iter().map(|t| distance(*t)).max().unwrap();
    let first = passing(&st, &[]);
    assert!(!first.is_empty());
    assert!(first.iter().all(|t| distance(*t) == farthest));
    assert!(first.iter().all(|t| empty_neighbors.contains(t)));
    assert_eq!(
        first.len(),
        empty_neighbors
            .iter()
            .filter(|t| distance(**t) == farthest)
            .count(),
        "o empate passa inteiro"
    );
    // Com a primeira casa escolhida (vaga 0), a próxima mais longe passa e ela não.
    st.ctx.set(Key::GripHex0, Val::Hex(hex(first[0])));
    let second = passing(&st, &[Key::GripHex0]);
    assert!(!second.contains(&first[0]));
    let rest: Vec<u16> = empty_neighbors
        .iter()
        .copied()
        .filter(|t| *t != first[0])
        .collect();
    let next = rest.iter().map(|t| distance(*t)).max().unwrap();
    assert!(second.iter().all(|t| distance(*t) == next));
}

/// Mrak, Stone Grip: o lote é de 3 Rock ou nada. Com ficha no tabuleiro, as 3 saem antes (a
/// ficha tirada libera o estoque) e só então vem a escolha das casas; sem 3 casas vazias ao lado
/// do alvo, o passo opcional termina sem pedir nada.
#[test]
fn place_token_batch_removes_the_supply_first_and_skips_when_it_does_not_fit() {
    use goa2::domain::state::TokenType;
    let setup = || {
        let (g, mut st) = game(&["Mrak"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 4);
        st.place(me, line[0]);
        st.place(brogan, line[2]);
        (g, st)
    };
    let grip = |g: &Game, st: &State| {
        let card = card_by_effect(g, 0, "stone_grip");
        goa2::effects::get_steps(g, st, 0, card)
    };
    let rocks_on_board = |st: &State| {
        st.token_pool[TokenType::Rock as usize]
            .iter()
            .filter(|t| st.pos[**t as usize].is_some())
            .count()
    };

    // Estoque livre: alvo, três escolhas de casa, e as 3 fichas no tabuleiro.
    let (g, mut st) = setup();
    let frames = grip(&g, &st);
    run_frames(&g, &mut st, frames);
    let prompts = answer_first_each(&g, &mut st);
    let places: Vec<&String> = prompts
        .iter()
        .filter(|p| p.starts_with("Place rock"))
        .collect();
    assert_eq!(places.len(), 3, "{prompts:?}");
    assert_eq!(rocks_on_board(&st), 3);
    let placed: Vec<u16> = st.token_pool[TokenType::Rock as usize]
        .iter()
        .filter_map(|t| st.pos[*t as usize])
        .collect();
    assert_eq!(placed.len(), 3);

    // As 3 fichas no tabuleiro: o dono tira as 3 (a primeira opção de cada vez), e só depois
    // escolhe as casas. Nenhuma ficha do lote é oferecida para sair.
    let (g, mut st) = setup();
    let rocks = st.token_pool[TokenType::Rock as usize].clone();
    let far: Vec<u16> = (0..g.board.tiles.len() as u16)
        .filter(|t| st.occupant[*t as usize].is_none() && !g.board.tile(*t).terrain)
        .rev()
        .take(3)
        .collect();
    for (rock, tile) in rocks.iter().zip(&far) {
        st.place(*rock, *tile);
    }
    let frames = grip(&g, &st);
    run_frames(&g, &mut st, frames);
    let prompts = answer_first_each(&g, &mut st);
    let removals = prompts
        .iter()
        .filter(|p| p.starts_with("Select a rock token to remove"))
        .count();
    assert_eq!(removals, 3, "{prompts:?}");
    let first_place = prompts
        .iter()
        .position(|p| p.starts_with("Place rock"))
        .unwrap();
    assert!(
        prompts[..first_place]
            .iter()
            .filter(|p| p.starts_with("Select a rock token to remove"))
            .count()
            == 3
    );
    assert_eq!(rocks_on_board(&st), 3);

    // Sem 3 casas vazias ao lado do alvo: o lote não cabe, nada é pedido e nada é colocado.
    let (g, mut st) = setup();
    let brogan = st.hero_entity(1);
    let at = st.pos[brogan as usize].unwrap();
    let mut blockers = st
        .minions
        .iter()
        .flatten()
        .copied()
        .collect::<Vec<_>>()
        .into_iter();
    let mut left = 4;
    for n in g.board.neighbors[at as usize].iter().flatten() {
        if left > 0 && st.occupant[*n as usize].is_none() && !g.board.tile(*n).terrain {
            // Qualquer peça vale como obstáculo: um lacaio da reserva ou uma ficha.
            let piece = blockers.next().unwrap();
            if st.pos[piece as usize].is_some() {
                st.remove(piece);
            }
            st.place(piece, *n);
            left -= 1;
        }
    }
    let empty_around = g.board.neighbors[at as usize]
        .iter()
        .flatten()
        .filter(|n| st.occupant[**n as usize].is_none() && !g.board.tile(**n).terrain)
        .count();
    assert!(empty_around < 3, "preparo: só {empty_around} casas vazias");
    let frames = grip(&g, &st);
    run_frames(&g, &mut st, frames);
    let prompts = answer_first_each(&g, &mut st);
    assert!(
        prompts.iter().all(|p| !p.starts_with("Place rock")),
        "{prompts:?}"
    );
    assert_eq!(rocks_on_board(&st), 0);
}

/// Mrak, Fissure: `PlaceTokensInLineStep` põe uma Rock em cada uma das 3 primeiras casas vazias
/// da reta, pulando as casas com obstáculo, e guarda a lista; sem estoque livre, o dono tira a
/// que falta e a reta é recalculada.
#[test]
fn place_tokens_in_line_skips_obstacles_and_takes_the_first_three_empty_spaces() {
    use goa2::domain::state::TokenType;
    use goa2::engine::steps::markers::PlaceTokensInLine;
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 7);
    let hex = |t: u16| g.board.tile(t).hex;
    st.place(me, line[0]);
    // O Brogan ao lado fixa a direção; um obstáculo na terceira casa é pulado.
    st.place(brogan, line[3]);
    st.ctx.set(Key::FissureDirRef, Val::Hex(hex(line[1])));
    let step = || PlaceTokensInLine {
        token_type: TokenType::Rock,
        origin: UnitRef::Actor,
        direction_ref_key: Key::FissureDirRef,
        output_key: Some(Key::FissureRockHexes),
    };
    run(&g, &mut st, vec![step().into()]);
    let expected = [line[1], line[2], line[4]];
    for t in expected {
        let occupant = st.occupant[t as usize].expect("ficha na casa");
        assert!(matches!(
            st.entities[occupant as usize].kind,
            EntityKind::Token(TokenType::Rock)
        ));
    }
    assert_eq!(
        st.ctx.get(Key::FissureRockHexes),
        Some(&Val::List(
            expected.iter().map(|t| Val::Hex(hex(*t))).collect()
        ))
    );
    assert!(st.occupant[line[5] as usize].is_none());

    // Sem estoque livre: a quarta rodada tira uma antes de colocar.
    let (g, mut st) = game(&["Mrak"], &["Brogan"]);
    let me = st.hero_entity(0);
    let line = free_line(&g, &st, 8);
    st.place(me, line[0]);
    let rocks = st.token_pool[TokenType::Rock as usize].clone();
    for (rock, tile) in rocks.iter().zip([line[6], line[7], line[5]]) {
        st.place(*rock, tile);
    }
    let hex = |t: u16| g.board.tile(t).hex;
    st.ctx.set(Key::FissureDirRef, Val::Hex(hex(line[1])));
    run(&g, &mut st, vec![step().into()]);
    let request = st.request.clone().expect("o dono escolhe a ficha a tirar");
    assert!(request.options.len() == 3);
    let prompts = answer_first_each(&g, &mut st);
    assert!(prompts.len() <= 3, "{prompts:?}");
    let on_board = rocks
        .iter()
        .filter(|t| st.pos[**t as usize].is_some())
        .count();
    assert_eq!(
        on_board, 3,
        "as 3 fichas no tabuleiro depois de reposicionar"
    );
}

/// Mrak, Stone Carapace e Rock Solid (DISCARD_SHIELD): a carta jogada recebe o descarte forçado
/// no lugar de uma da mão (a escolha oferece a mão e, depois, a carta-escudo) e também pode ser
/// usada na reação de defesa; quando é descartada, o efeito sai junto.
#[test]
fn discard_shield_card_takes_the_forced_discard_and_the_defense() {
    use goa2::data::CardState;
    let setup = |with_shield: bool| {
        let (g, mut st) = game(&["Mrak"], &["Brogan"]);
        let me = st.hero_entity(0);
        let line = free_line(&g, &st, 1);
        st.place(me, line[0]);
        let carapace = card_by_effect(&g, 0, "stone_carapace");
        st.heroes[0].hand.retain(|c| *c != carapace);
        st.heroes[0].played = vec![Some(carapace)];
        st.cards[carapace as usize].state = CardState::Resolved;
        st.cards[carapace as usize].facedown = false;
        if with_shield {
            let scope = EffectScope {
                shape: Shape::Point,
                range: 0,
                origin: Some(me),
                affects: AffectsFilter::AllUnits,
            };
            let effect = ActiveEffect {
                source: me,
                source_card: Some(carapace),
                is_active: true,
                ..ActiveEffect::new(EffectType::DiscardShield, scope, DurationType::ThisRound)
            };
            create_effect(&g, &mut st, effect);
        }
        st.ctx.set(Key::VictimId, Val::Entity(me));
        (g, st, carapace)
    };
    let discard = Step::ForceDiscard {
        victim_key: Key::VictimId,
        immunity_source: None,
    };

    // Sem o escudo, só a mão.
    let (g, mut st, carapace) = setup(false);
    run(&g, &mut st, vec![discard.clone()]);
    let hand: Vec<Sel> = st.heroes[0].hand.iter().map(|c| Sel::Card(*c)).collect();
    assert_eq!(st.request.as_ref().unwrap().options, hand);

    // Com o escudo, a mão e depois a carta jogada; escolhê-la a descarta e acaba com o efeito.
    let (g, mut st, carapace2) = setup(true);
    assert_eq!(carapace, carapace2);
    run(&g, &mut st, vec![discard]);
    let mut with_shield = hand.clone();
    with_shield.push(Sel::Card(carapace));
    assert_eq!(st.request.as_ref().unwrap().options, with_shield);
    submit_input(&mut st, Sel::Card(carapace)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.heroes[0].played[0].is_none());
    assert!(st.heroes[0].discard.contains(&carapace));
    assert!(!goa2::engine::active::has_type(
        &st,
        EffectType::DiscardShield
    ));

    // A reação de defesa também oferece a carta-escudo (defesa secundária), depois da mão.
    let (g, mut st, carapace) = setup(true);
    st.ctx.set(Key::AttackDamage, Val::Int(3));
    run(
        &g,
        &mut st,
        vec![Step::ReactionWindow {
            target_key: Key::VictimId,
        }],
    );
    let request = st.request.clone().unwrap();
    assert!(request.options.contains(&Sel::Card(carapace)));
    assert_eq!(request.options.last(), Some(&Sel::Choice(Choice::Pass)));
    let hand_defenders = request
        .options
        .iter()
        .position(|o| *o == Sel::Card(carapace));
    assert_eq!(
        hand_defenders,
        Some(request.options.len() - 2),
        "a carta-escudo vem depois das cartas da mão"
    );
}

/// Mrak, ultimate (Rock and a Hard Place): só do nível 8, uma vez por turno, e cada herói
/// inimigo ao lado de uma Rock do grupo descarta uma carta (imune, não).
#[test]
fn offer_rock_ultimate_asks_once_and_makes_the_adjacent_enemy_discard() {
    use goa2::engine::steps::markers::OfferRockUltimate;
    let setup = || {
        let (g, mut st) = game(&["Mrak"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 5);
        st.place(me, line[0]);
        st.place(brogan, line[3]);
        // A Rock vai em line[2], ao lado do Brogan.
        st.ctx
            .set(Key::StompVacated, Val::Hex(g.board.tile(line[2]).hex));
        (g, st)
    };
    let offer = || OfferRockUltimate {
        hex_keys: &[Key::StompVacated],
        hexes_key: None,
    };

    // Abaixo do nível 8, nada.
    let (g, mut st) = setup();
    run(&g, &mut st, vec![offer().into()]);
    assert!(st.request.is_none());

    // No nível 8: pergunta; "Apply" faz o Brogan descartar, e uma segunda oferta não pergunta.
    let (g, mut st) = setup();
    st.heroes[0].level = 8;
    let hand_before = st.heroes[1].hand.len();
    run(&g, &mut st, vec![offer().into(), offer().into()]);
    let request = st.request.clone().expect("a ultimate pergunta");
    assert_eq!(request.options, vec![Sel::Int(1), Sel::Int(0)]);
    submit_input(&mut st, Sel::Int(1)).unwrap();
    process_stack(&g, &mut st);
    let discard = st.request.clone().expect("o Brogan escolhe o descarte");
    assert_eq!(discard.player, goa2::engine::Player::Hero(1));
    submit_input(&mut st, discard.options[0]).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none(), "a segunda oferta não pergunta");
    assert_eq!(st.heroes[1].hand.len(), hand_before - 1);

    // "Skip" não gasta a oferta: a próxima pergunta de novo.
    let (g, mut st) = setup();
    st.heroes[0].level = 8;
    run(&g, &mut st, vec![offer().into(), offer().into()]);
    submit_input(&mut st, Sel::Int(0)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_some(), "recusar não marca como usada");
}

/// Os tamanhos que a régua de velocidade pressupõe (`docs/construcao.md`): uma variante nova
/// grande demais engorda toda cópia da pilha de passos. Passo grande vai em `Box`.
#[test]
fn hot_path_types_keep_their_size() {
    use goa2::engine::Frame;
    assert_eq!(size_of::<Step>(), 32);
    assert_eq!(size_of::<Filter>(), 32);
    assert_eq!(size_of::<Frame>(), 56);
    assert_eq!(size_of::<SelectStep>(), 128);
    assert_eq!(size_of::<State>(), 552);
    assert_eq!(size_of::<ActiveEffect>(), 128);
}

/// Uma casa livre (sem terreno nem ocupante) a `distance` casas de `from`.
fn free_tile_at(game: &Game, st: &State, from: EntityId, distance: u8) -> u16 {
    let origin = game.board.tile(st.pos[from as usize].unwrap()).hex;
    (0..game.board.tiles.len() as u16)
        .find(|t| {
            game.board.tile(*t).hex.distance(origin) == distance
                && !game.board.tile(*t).terrain
                && st.occupant[*t as usize].is_none()
        })
        .unwrap()
}

/// O `board_entities` da visão de quem joga.
fn board_entities(game: &Game, st: &State) -> serde_json::Value {
    goa2::domain::view::build(game, st, goa2::domain::view::Viewer::All)["board_entities"].clone()
}

/// Trinkets, `PlaceTurretStep` e `RemoveTurretStep`: a Turret é uma só, obstáculo, só muda de lugar
/// ou sai; a visão a lista depois da primeira colocação, e sem casa quando sai. Ocupada por outra
/// coisa, ou fora do tabuleiro ao tirar, o passo obrigatório aborta (o opcional, não).
#[test]
fn turret_is_a_single_obstacle_that_moves_and_leaves_the_board() {
    let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let turret = st.turret().expect("a partida da Trinkets tem a Turret");
    assert_eq!(st.pos[turret as usize], None);
    assert_eq!(board_entities(&g, &st), serde_json::json!([]));
    let (a, b) = (free_tile_at(&g, &st, me, 1), free_tile_at(&g, &st, me, 2));
    let place = |hex_key: Key| Step::PlaceTurret {
        hex_key,
        owner: Some(0),
        output_key: Some(Key::SalvageTurretId),
    };
    st.ctx
        .set(Key::SalvageTurretHex, Val::Hex(g.board.tile(a).hex));
    run(&g, &mut st, vec![place(Key::SalvageTurretHex)]);
    assert_eq!(st.pos[turret as usize], Some(a));
    assert_eq!(st.occupant[a as usize], Some(turret));
    assert!(
        goa2::engine::rules::is_obstacle_for_actor(&g, &st, a, Some(me)),
        "a Turret ocupa a casa e conta como obstáculo"
    );
    assert_eq!(st.ctx.entity(Key::SalvageTurretId), Some(turret));
    let listed = board_entities(&g, &st);
    assert_eq!(listed[0]["entity_kind"], "turret");
    assert_eq!(listed[0]["owner_id"], g.heroes[0].id.as_str());
    assert_eq!(listed[0]["hex"]["q"], g.board.tile(a).hex.q);

    // Recolocar muda de lugar (a de antes fica livre) e a Turret continua uma só.
    st.ctx
        .set(Key::SalvageTurretHex, Val::Hex(g.board.tile(b).hex));
    run(&g, &mut st, vec![place(Key::SalvageTurretHex)]);
    assert_eq!(st.pos[turret as usize], Some(b));
    assert_eq!(st.occupant[a as usize], None);
    assert_eq!(board_entities(&g, &st).as_array().unwrap().len(), 1);

    // Casa de outra unidade: o passo obrigatório aborta e a Turret fica onde estava.
    let onto_brogan = st.pos[brogan as usize].unwrap();
    st.ctx.set(
        Key::SalvageTurretHex,
        Val::Hex(g.board.tile(onto_brogan).hex),
    );
    run(&g, &mut st, vec![place(Key::SalvageTurretHex)]);
    assert_eq!(st.pos[turret as usize], Some(b));

    // Sai do tabuleiro: a visão a mantém, sem casa. Tirar de novo aborta, sem pânico.
    run(&g, &mut st, vec![Step::RemoveTurret { output_key: None }]);
    assert_eq!(st.pos[turret as usize], None);
    assert_eq!(st.occupant[b as usize], None);
    assert_eq!(board_entities(&g, &st)[0]["hex"], serde_json::Value::Null);
    run(&g, &mut st, vec![Step::RemoveTurret { output_key: None }]);
    assert_eq!(st.pos[turret as usize], None);

    // A Turret não é unidade nem ficha: nenhuma seleção a oferece.
    st.ctx
        .set(Key::SalvageTurretHex, Val::Hex(g.board.tile(a).hex));
    run(&g, &mut st, vec![place(Key::SalvageTurretHex)]);
    for target in [
        goa2::engine::steps::TargetType::Unit,
        goa2::engine::steps::TargetType::UnitOrToken,
    ] {
        let offered = goa2::engine::steps::selection::board_candidates(target, &g, &st);
        assert!(!offered.contains(&Cand::Entity(turret)), "{target:?}");
    }
}

/// Trinkets, `ResolvePreActionDiscardStep`: com o Disruptor ativo no herói inimigo no raio da
/// Turret, ele descarta antes da ação primária e o efeito é gasto; sem carta, só o `Grid`
/// (`discard_or_defeat`) o derrota e o efeito fica; fora do raio, nada.
#[test]
fn pre_action_discard_spends_on_a_discard_and_defeats_only_without_cards() {
    use goa2::engine::HeroRef;
    use goa2::engine::steps::cards::PreActionDiscard;
    let setup = |discard_or_defeat: bool| {
        let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
        let (me, victim) = (st.hero_entity(0), st.hero_entity(1));
        let turret = st.turret().unwrap();
        st.place(turret, free_tile_at(&g, &st, victim, 1));
        let effect = ActiveEffect {
            source: me,
            discard_or_defeat,
            ..ActiveEffect::new(
                EffectType::PreActionDiscard,
                EffectScope {
                    shape: Shape::Radius,
                    range: 2,
                    origin: Some(turret),
                    affects: AffectsFilter::EnemyHeroes,
                },
                DurationType::ThisTurn,
            )
        };
        goa2::engine::active::create_effect(&g, &mut st, effect).unwrap();
        (g, st)
    };
    let step = || Step::ResolvePreActionDiscard(PreActionDiscard::new(HeroRef::Id(1), true));

    // Com cartas: descarta uma e o efeito sai (não dispara de novo).
    let (g, mut st) = setup(false);
    let hand = st.heroes[1].hand.len();
    run(&g, &mut st, vec![step()]);
    assert!(st.request.is_some(), "o herói escolhe a carta a descartar");
    answer_first_each(&g, &mut st);
    assert_eq!(st.heroes[1].hand.len(), hand - 1);
    assert!(st.active_effects.is_empty(), "o descarte gasta o efeito");
    run(&g, &mut st, vec![step()]);
    assert_eq!(st.heroes[1].hand.len(), hand - 1);

    // Sem cartas: o Jolt e o Pulse ("se puder") não fazem nada e o efeito fica.
    let (g, mut st) = setup(false);
    st.heroes[1].hand.clear();
    run(&g, &mut st, vec![step()]);
    assert!(st.has_board_presence(&g, 1));
    assert_eq!(st.active_effects.len(), 1);

    // Sem cartas, o Grid derrota o herói e o efeito fica (só descarte gasta).
    let (g, mut st) = setup(true);
    st.heroes[1].hand.clear();
    run(&g, &mut st, vec![step()]);
    assert!(!st.has_board_presence(&g, 1), "derrotado");
    assert_eq!(st.active_effects.len(), 1);

    // Fora do raio da Turret, nada acontece.
    let (g, mut st) = setup(false);
    let far = free_tile_at(&g, &st, st.turret().unwrap(), 4);
    let victim = st.hero_entity(1);
    st.remove(victim);
    st.place(victim, far);
    let hand = st.heroes[1].hand.len();
    run(&g, &mut st, vec![step()]);
    assert!(st.request.is_none());
    assert_eq!(st.heroes[1].hand.len(), hand);

    // O caminho do defensor (`combat.rs`) acha o herói pela chave e, derrotado, segue sem abortar
    // a ação do atacante.
    let defender_step = |abort_on_defeat: bool| {
        Step::ResolvePreActionDiscard(PreActionDiscard::new(
            HeroRef::Key(Key::DefenderId),
            abort_on_defeat,
        ))
    };
    let (g, mut st) = setup(false);
    let victim = st.hero_entity(1);
    st.ctx.set(Key::DefenderId, Val::Entity(victim));
    let hand = st.heroes[1].hand.len();
    run(&g, &mut st, vec![defender_step(false)]);
    assert!(st.request.is_some(), "o defensor também descarta");
    answer_first_each(&g, &mut st);
    assert_eq!(st.heroes[1].hand.len(), hand - 1);
    // Derrotado: o passo do defensor termina e o resto segue; o da vez do herói aborta.
    for (abort_on_defeat, follows) in [(false, true), (true, false)] {
        let (g, mut st) = setup(false);
        let victim = st.hero_entity(1);
        st.ctx.set(Key::DefenderId, Val::Entity(victim));
        st.remove(victim);
        let after = Step::SetContextFlag {
            key: Key::SalvageChoice,
            value: Val::Int(7),
        };
        run(&g, &mut st, vec![defender_step(abort_on_defeat), after]);
        assert_eq!(st.ctx.some(Key::SalvageChoice).is_some(), follows);
    }
}

/// Trinkets, a aura da Barrier: o efeito preso à ficha (`token`) dá +1 de defesa a quem
/// está ao lado dela, não acaba por duração nem com quem o criou, e sai quando a ficha sai.
#[test]
fn token_bound_effect_lives_and_dies_with_its_token() {
    use goa2::engine::active::{
        collect_turn_expiry, create_token_effect_step, expire_by_source, expire_effects,
    };
    let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
    let me = st.hero_entity(0);
    let beside = free_tile_at(&g, &st, me, 1);
    st.ctx
        .set(Key::BarrierHex0, Val::Hex(g.board.tile(beside).hex));
    let aura = ActiveEffect::new(
        EffectType::AreaStatModifier,
        EffectScope {
            shape: Shape::Adjacent,
            range: 0,
            origin: None,
            affects: AffectsFilter::SelfAndFriendlyHeroes,
        },
        DurationType::Passive,
    );
    let aura = ActiveEffect {
        stat_type: Some(Stat::Defense),
        stat_value: 1,
        ..aura
    };
    run_frames(
        &g,
        &mut st,
        vec![
            Step::PlaceToken(goa2::engine::steps::markers::PlaceToken {
                output_key: Some(Key::BarrierToken0),
                ..goa2::engine::steps::markers::PlaceToken::new(
                    goa2::domain::state::TokenType::Barrier,
                    Key::BarrierHex0,
                )
            })
            .into(),
            create_token_effect_step(Key::BarrierToken0, aura),
        ],
    );
    let token = st.ctx.entity(Key::BarrierToken0).unwrap();
    assert_eq!(st.active_effects.len(), 1);
    let effect = &st.active_effects[0];
    assert!(effect.token.is_some() && effect.source_card.is_none());
    assert_eq!(effect.token, effect.scope.origin);
    assert_eq!(effect.scope.origin, Some(token));
    let defense =
        |st: &State, unit| goa2::engine::rules::computed_stat(&g, st, unit, Stat::Defense, 3);
    assert_eq!(defense(&st, me), 4, "ao lado da Barrier: +1 de defesa");
    st.remove(me);
    st.place(me, free_tile_at(&g, &st, token, 3));
    assert_eq!(defense(&st, me), 3, "longe da Barrier, sem o bônus");
    st.remove(me);
    st.place(me, free_tile_at(&g, &st, token, 1));
    assert_eq!(defense(&st, me), 4);

    // Nenhuma varredura por duração a toca, nem a derrota de quem a criou.
    assert!(collect_turn_expiry(&st).1.is_empty());
    for duration in [
        DurationType::Passive,
        DurationType::ThisTurn,
        DurationType::ThisRound,
    ] {
        expire_effects(&mut st, duration);
    }
    expire_by_source(&g, &mut st, me);
    assert_eq!(st.active_effects.len(), 1);

    // Sai com a ficha.
    run(
        &g,
        &mut st,
        vec![Step::RemoveToken {
            token: UnitRef::Id(token),
        }],
    );
    assert!(st.active_effects.is_empty());
    assert_eq!(defense(&st, me), 3);
}

/// Silverarrow contra a Trinkets (achado na caça em escala): o `CountMatchFilter` e o filtro de
/// casa da carga contam só unidades (`get_unit`), nunca a Turret ao lado do alvo.
#[test]
fn count_match_and_charge_anchor_ignore_the_turret() {
    let (g, mut st) = game(&["Trinkets"], &["Brogan"]);
    let (trinkets, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let turret = st.turret().unwrap();
    st.current_actor = Some(trinkets);

    // "O alvo está isolado": nenhuma outra unidade ao lado dele (o `min` 1 tira ele mesmo).
    let isolated = Filter::CountMatch {
        sub_filters: vec![Filter::Range(goa2::engine::filters::RangeFilter {
            min: Some(1),
            max: Some(1),
            origin_hex_key: Some(Key::CmfOriginHex),
            ..Default::default()
        })],
        min_count: 0,
        max_count: Some(0),
        include_tokens: false,
    };
    let is_isolated = |st: &State| isolated.bind(&g, st).check(&g, st, Cand::Entity(brogan));
    st.place(turret, free_tile_at(&g, &st, brogan, 1));
    assert!(is_isolated(&st), "a Turret ao lado não conta como unidade");
    st.remove(trinkets);
    st.place(trinkets, free_tile_at(&g, &st, brogan, 1));
    assert!(!is_isolated(&st), "um herói ao lado conta");

    // A carga ancora em inimigo ao lado da casa: a Turret não serve de âncora.
    st.remove(trinkets);
    st.place(trinkets, free_tile_at(&g, &st, brogan, 5));
    st.remove(turret);
    st.place(turret, free_tile_at(&g, &st, brogan, 4));
    let beside_turret = free_tile_at(&g, &st, turret, 1);
    let anchor = |st: &State, t: u16| {
        Filter::ChargeAnchor { heroes_only: false }
            .bind(&g, st)
            .check(&g, st, Cand::Tile(t))
    };
    assert!(!anchor(&st, beside_turret));
    let beside_brogan = free_tile_at(&g, &st, brogan, 1);
    assert!(anchor(&st, beside_brogan), "o inimigo ao lado ancora");
}

/// Ursafar, `CheckUnitOnBoardStep`: `True` com a unidade da chave no tabuleiro; sem a chave ou
/// com a unidade já removida, `None` (a chave existe com `None`, como no Python).
#[test]
fn check_unit_on_board_tells_a_removed_unit_from_a_present_one() {
    let (g, mut st) = game(&["Ursafar"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    let check = || Step::CheckUnitOnBoard {
        unit_key: Key::VictimId,
        output_key: Key::TargetNotRemoved,
    };
    run(&g, &mut st, vec![check()]);
    assert_eq!(st.ctx.get(Key::TargetNotRemoved), Some(&Val::None));
    st.ctx.set(Key::VictimId, Val::Entity(brogan));
    run(&g, &mut st, vec![check()]);
    assert_eq!(st.ctx.get(Key::TargetNotRemoved), Some(&Val::Bool(true)));
    st.remove(brogan);
    run(&g, &mut st, vec![check()]);
    assert_eq!(st.ctx.get(Key::TargetNotRemoved), Some(&Val::None));
}

/// Ursafar, Tear: `SpendAdditionalLifeCounterStep` tira a vida do time da vítima (nunca abaixo de
/// 0) e avisa com o alvo e o motivo; sem vidas, o time perde (o evento de fim sai do passo, e o
/// `TriggerGameOverStep` repete o evento ao encerrar). Sem herói na chave, nada acontece.
#[test]
fn spend_additional_life_counter_takes_a_life_and_can_end_the_game() {
    use goa2::domain::board::Team;
    use goa2::domain::state::Phase;
    use goa2::domain::wire::{Events, event_json};
    let (g, mut st) = game(&["Ursafar"], &["Brogan"]);
    st.events = Events::on();
    st.phase = Phase::Resolution;
    let brogan = st.hero_entity(1);
    let spend = || Step::SpendAdditionalLifeCounter {
        victim_key: Key::TearVictim,
        amount: 1,
    };
    let lives = st.lives[Team::Blue.index()];
    run(&g, &mut st, vec![spend()]);
    assert_eq!(st.lives[Team::Blue.index()], lives, "sem herói na chave");
    assert!(st.take_events().is_empty());
    st.ctx.set(Key::TearVictim, Val::Entity(brogan));
    run(&g, &mut st, vec![spend()]);
    assert_eq!(st.lives[Team::Blue.index()], lives - 1);
    let events = st.take_events();
    assert_eq!(events.len(), 1);
    let json = event_json(&g, &st, &events[0]);
    assert_eq!(json["event_type"], "LIFE_COUNTER_CHANGED");
    assert_eq!(json["target_id"], g.heroes[1].id.as_str());
    assert_eq!(json["metadata"]["team"], "BLUE");
    assert_eq!(json["metadata"]["change"], -1);
    assert_eq!(json["metadata"]["remaining"], lives - 1);
    assert_eq!(json["metadata"]["reason"], "additional_life_counter");
    assert_eq!(st.phase, Phase::Resolution);

    st.lives[Team::Blue.index()] = 1;
    run(&g, &mut st, vec![spend()]);
    assert_eq!(st.lives[Team::Blue.index()], 0);
    assert_eq!((st.phase, st.winner), (Phase::GameOver, Some(Team::Red)));
    let events: Vec<_> = st
        .take_events()
        .iter()
        .map(|e| event_json(&g, &st, e))
        .collect();
    let names: Vec<_> = events
        .iter()
        .map(|j| j["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["LIFE_COUNTER_CHANGED", "GAME_OVER", "GAME_OVER"]);
    assert_eq!(events[1]["metadata"]["reason"], "annihilation");
    assert_eq!(events[1]["metadata"]["winning_team"], "RED");
    assert_eq!(events[2]["metadata"]["condition"], "ANNIHILATION");
}

/// Ursafar, Unbound Fury: toda carta resolvida do herói conta como ativa no nível 8 (e só dele),
/// e a carta com efeito ativo conta sempre (`Card.is_active`).
#[test]
fn unbound_fury_makes_every_resolved_card_active() {
    use goa2::data::CardState;
    use goa2::engine::rules::{card_is_active, has_unbound_fury};
    let (g, mut st) = game(&["Ursafar"], &["Brogan"]);
    let card = st.heroes[0].hand[0];
    let other = st.heroes[1].hand[0];
    st.cards[card as usize].state = CardState::Resolved;
    st.cards[other as usize].state = CardState::Resolved;
    assert!(!has_unbound_fury(&g, &st, 0) && !card_is_active(&g, &st, card));
    st.heroes[0].level = 8;
    assert!(has_unbound_fury(&g, &st, 0));
    assert!(card_is_active(&g, &st, card), "resolvida, no nível 8");
    assert!(!card_is_active(&g, &st, other), "carta de outro herói");
    st.cards[card as usize].state = CardState::Hand;
    assert!(!card_is_active(&g, &st, card), "só resolvida");
    st.heroes[0].level = 7;
    st.cards[card as usize].state = CardState::Resolved;
    st.heroes[1].level = 8;
    assert!(
        !has_unbound_fury(&g, &st, 1),
        "a ultimate do Brogan não é a do Ursafar"
    );
    assert!(!card_is_active(&g, &st, card));
    // O pedido de upgrade leva a carta inteira (`Card.model_dump`): o campo segue a conta.
    let flag = |st: &State, c| {
        goa2::domain::wire::card_json(&g, st, c)["enraged_active_override"]
            .as_bool()
            .unwrap()
    };
    assert!(!flag(&st, card));
    st.heroes[0].level = 8;
    assert!(flag(&st, card));
    assert!(!flag(&st, other), "carta de outro herói");
    st.heroes[0].level = 7;
    // Efeito ativo da própria carta.
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: None,
        affects: AffectsFilter::SelfOnly,
    };
    let mut effect = ActiveEffect::new(EffectType::Enraged, scope, DurationType::ThisRound);
    effect.source_card = Some(card);
    effect.is_active = true;
    create_effect(&g, &mut st, effect).unwrap();
    assert!(card_is_active(&g, &st, card));
}

/// A resposta da runa que o jogador dá ao pedido pendente.
fn answer_rune(g: &Game, st: &mut State, rune: goa2::data::Rune) {
    submit_input(st, Sel::Rune(rune)).unwrap();
    process_stack(g, st);
}

/// `PlaceRunesStep` (Snorri, Inscribe the Runes): 3 perguntas, a quarta runa sobra e é posta
/// sozinha; só no fim o `rune_slots` do herói é trocado, e sai `RUNES_PLACED` com as 4 vagas.
#[test]
fn place_runes_asks_three_and_places_the_last_one() {
    use goa2::data::Rune;
    use goa2::domain::wire::{Events, event_json};
    use goa2::engine::Player;
    let (g, mut st) = game(&["Snorri"], &["Brogan"]);
    st.events = Events::on();
    assert_eq!(st.heroes[0].rune_slots, None);
    run(
        &g,
        &mut st,
        vec![Step::PlaceRunes {
            hero: 0,
            placed: [None; 4],
        }],
    );
    let asked = |st: &State| st.request.clone().unwrap();
    let request = asked(&st);
    assert_eq!(request.kind, ReqKind::SelectOption);
    assert_eq!(request.player, Player::Hero(0));
    let all: Vec<Sel> = [Rune::Axe, Rune::Bird, Rune::Anvil, Rune::Horn]
        .map(Sel::Rune)
        .into();
    assert_eq!(request.options, all);
    answer_rune(&g, &mut st, Rune::Anvil);
    assert_eq!(
        asked(&st).options,
        [Rune::Axe, Rune::Bird, Rune::Horn].map(Sel::Rune).to_vec()
    );
    assert_eq!(st.heroes[0].rune_slots, None, "só no fim");
    // O texto da resposta (o nome da runa) vira a runa.
    let text = serde_json::json!("bird");
    let parsed = goa2::engine::session::selection_from_json(&g, &st, 0, &text);
    assert_eq!(parsed, Some(Sel::Rune(Rune::Bird)));
    answer_rune(&g, &mut st, Rune::Horn);
    assert_eq!(
        asked(&st).options,
        [Rune::Axe, Rune::Bird].map(Sel::Rune).to_vec()
    );
    answer_rune(&g, &mut st, Rune::Axe);
    assert!(st.request.is_none(), "a última runa vai sozinha");
    let slots = [Rune::Anvil, Rune::Horn, Rune::Axe, Rune::Bird];
    assert_eq!(st.heroes[0].rune_slots, Some(slots));
    let events = st.take_events();
    assert_eq!(events.len(), 1);
    let json = event_json(&g, &st, &events[0]);
    assert_eq!(json["event_type"], "RUNES_PLACED");
    assert_eq!(
        json["metadata"]["rune_slots"],
        serde_json::json!({"1": "anvil", "2": "horn", "3": "axe", "4": "bird"})
    );
}

/// `ChooseRuneStep`: uma só opção é escolhida sem perguntar; com várias quem age escolhe (e uma
/// runa que não é opção pergunta de novo); `matches_key` fica `True` só se a runa cumpre a
/// condição (senão `None`) e `color_key` guarda a cor da runa escolhida.
#[test]
fn choose_rune_asks_the_actor_and_records_matching_and_color() {
    use goa2::data::{Color, Rune};
    use goa2::engine::Player;
    use goa2::engine::steps::runes::ChooseRune;
    let (g, mut st) = game(&["Snorri"], &["Brogan"]);
    let choose = |options: Vec<Rune>| {
        Step::ChooseRune(Box::new(ChooseRune {
            matching: vec![Rune::Axe],
            matches_key: Some(Key::SnorriOathRuneMatches),
            colors: vec![(Rune::Axe, Color::Silver), (Rune::Horn, Color::Green)],
            color_key: Some(Key::RbDiscardColor),
            ..ChooseRune::new(Key::SnorriOathRune, options, "Choose one active rune")
        }))
    };
    run(&g, &mut st, vec![choose(vec![Rune::Horn])]);
    assert!(st.request.is_none(), "uma opção só");
    assert_eq!(
        st.ctx.get(Key::SnorriOathRune),
        Some(&Val::Rune(Rune::Horn))
    );
    assert_eq!(st.ctx.get(Key::SnorriOathRuneMatches), Some(&Val::None));
    assert_eq!(
        st.ctx.get(Key::RbDiscardColor),
        Some(&Val::Color(Color::Green))
    );

    run(&g, &mut st, vec![choose(vec![Rune::Horn, Rune::Axe])]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.kind, ReqKind::SelectOption);
    assert_eq!(request.player, Player::Hero(0));
    assert_eq!(
        request.options,
        [Rune::Horn, Rune::Axe].map(Sel::Rune).to_vec()
    );
    answer_rune(&g, &mut st, Rune::Anvil);
    assert!(st.request.is_some(), "a Anvil não é opção");
    answer_rune(&g, &mut st, Rune::Axe);
    assert!(st.request.is_none());
    assert_eq!(st.ctx.get(Key::SnorriOathRune), Some(&Val::Rune(Rune::Axe)));
    assert_eq!(
        st.ctx.get(Key::SnorriOathRuneMatches),
        Some(&Val::Bool(true))
    );
    assert_eq!(
        st.ctx.get(Key::RbDiscardColor),
        Some(&Val::Color(Color::Silver))
    );
}

/// `SnapshotAdjacentHeroesStep` e `ContextIdsFilter`: os heróis INIMIGOS ao lado do alvo, do
/// momento em que o passo roda; o filtro deixa passar só quem está na lista guardada.
#[test]
fn snapshot_adjacent_heroes_feeds_the_context_ids_filter() {
    let (g, mut st) = game(&["Snorri"], &["Brogan", "Rowenna"]);
    let (me, brogan, rowenna) = (st.hero_entity(0), st.hero_entity(1), st.hero_entity(2));
    put_next_to(&g, &mut st, me, brogan);
    put_next_to(&g, &mut st, rowenna, brogan);
    st.ctx.set(Key::TargetId, Val::Entity(brogan));
    let snapshot = || Step::SnapshotAdjacentHeroes {
        target_key: Key::TargetId,
        output_key: Key::RcAdjacent,
    };
    run(&g, &mut st, vec![snapshot()]);
    assert_eq!(
        st.ctx.get(Key::RcAdjacent),
        Some(&Val::List(vec![Val::Entity(rowenna)])),
        "o aliado e o próprio alvo ficam de fora"
    );
    // Quem sai de perto depois continua na lista; a escolha só oferece quem está nela.
    let far = free_tile_at(&g, &st, brogan, 4);
    st.place(rowenna, far);
    let pick = SelectStep::unit(
        "Select",
        Key::RcDiscardVictim,
        vec![Filter::ContextIds {
            ids_key: Key::RcAdjacent,
        }],
    );
    run(&g, &mut st, vec![Step::Select(Box::new(pick))]);
    let request = st.request.clone().unwrap();
    assert_eq!(request.options, vec![Sel::Entity(rowenna)]);
    // Sem alvo no tabuleiro, a lista é vazia.
    st.request = None;
    st.stack.clear();
    st.ctx.set(Key::TargetId, Val::None);
    run(&g, &mut st, vec![snapshot()]);
    assert_eq!(st.ctx.get(Key::RcAdjacent), Some(&Val::List(Vec::new())));
}

/// `RetrieveAllDiscardedStep` (Ancestral, runa Anvil): todo o descarte do herói da chave volta à
/// mão, uma carta por vez, com `CARD_RETRIEVED` por carta.
#[test]
fn retrieve_all_discarded_returns_the_whole_pile() {
    use goa2::data::CardState;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Snorri"], &["Brogan"]);
    st.events = Events::on();
    let me = st.hero_entity(0);
    let (a, b) = (st.heroes[0].hand[0], st.heroes[0].hand[1]);
    st.heroes[0].hand.drain(0..2);
    st.heroes[0].discard = vec![a, b];
    for c in [a, b] {
        st.cards[c as usize].state = CardState::Discard;
    }
    let before = st.heroes[0].hand.len();
    st.ctx.set(Key::AbHero, Val::Entity(me));
    let all = || Step::RetrieveAllDiscarded {
        hero_key: Key::AbHero,
    };
    run(&g, &mut st, vec![all()]);
    assert!(st.heroes[0].discard.is_empty());
    assert_eq!(st.heroes[0].hand.len(), before + 2);
    assert!(st.heroes[0].hand.contains(&a) && st.heroes[0].hand.contains(&b));
    assert_eq!(st.cards[a as usize].state, CardState::Hand);
    assert_eq!(st.take_events().len(), 2);
    // Sem herói na chave, nada acontece.
    st.ctx.set(Key::AbHero, Val::None);
    run(&g, &mut st, vec![all()]);
    assert_eq!(st.heroes[0].hand.len(), before + 2);
}

/// `SwapItemCardStep` (Ancestral Grace, runa Bird): a carta de item e a nova (mesmo nível e cor,
/// fora de ITEM) trocam de lugar; o item passa de um atributo ao outro (a entrada do antigo fica,
/// em zero) e sai `ITEM_GAINED` do novo. A troca que não confere não faz nada.
#[test]
fn swap_item_card_moves_the_item_and_keeps_the_zero_entry() {
    use goa2::data::CardState;
    use goa2::domain::wire::{Events, event_json};
    let (g, mut st) = game(&["Snorri"], &["Brogan"]);
    st.events = Events::on();
    let me = st.hero_entity(0);
    let card = |id: &str| g.card_by_id(id).unwrap();
    // Nível II vermelho: Runecaster (item de defesa) e Runic Hammer (item de iniciativa);
    // o Runetrap é nível II verde.
    let (item, target, other_color) = (card("runecaster"), card("runic_hammer"), card("runetrap"));
    for c in [item, target, other_color] {
        st.heroes[0].hand.retain(|x| *x != c);
    }
    st.heroes[0].hand.push(target);
    st.heroes[0].hand.push(other_color);
    st.cards[item as usize].state = CardState::Item;
    st.cards[target as usize].state = CardState::Hand;
    st.cards[other_color as usize].state = CardState::Hand;
    st.heroes[0].items = vec![(Stat::Defense, 1)];
    st.ctx.set(Key::AbHero, Val::Entity(me));
    st.ctx.set(Key::AbItemCard, Val::Card(item));
    let swap = || Step::SwapItemCard {
        hero_key: Key::AbHero,
        item_card_key: Key::AbItemCard,
        target_card_key: Key::AbItemTarget,
    };
    // Cor diferente: nada acontece.
    st.ctx.set(Key::AbItemTarget, Val::Card(other_color));
    run(&g, &mut st, vec![swap()]);
    assert_eq!(st.cards[item as usize].state, CardState::Item);
    assert!(st.take_events().is_empty());

    st.ctx.set(Key::AbItemTarget, Val::Card(target));
    run(&g, &mut st, vec![swap()]);
    assert_eq!(st.cards[target as usize].state, CardState::Item);
    assert_eq!(st.cards[item as usize].state, CardState::Hand);
    assert!(st.heroes[0].hand.contains(&item) && !st.heroes[0].hand.contains(&target));
    assert_eq!(
        st.heroes[0].items,
        vec![(Stat::Defense, 0), (Stat::Initiative, 1)]
    );
    let events = st.take_events();
    assert_eq!(events.len(), 1);
    let json = event_json(&g, &st, &events[0]);
    assert_eq!(json["event_type"], "ITEM_GAINED");
    assert_eq!(json["metadata"]["stat_type"], "INITIATIVE");
    // Repetir: o alvo já é item.
    run(&g, &mut st, vec![swap()]);
    assert_eq!(st.heroes[0].items.len(), 2);
    assert!(st.take_events().is_empty());
}

/// Uma mina de `owner` (índice do herói) na casa `tile`: a primeira do estoque do tipo.
fn put_mine(st: &mut State, blast: bool, owner: u8, tile: u16) -> EntityId {
    use goa2::domain::state::TokenType;
    let kind = if blast {
        TokenType::MineBlast
    } else {
        TokenType::MineDud
    };
    let mine = st.token_pool[kind as usize]
        .iter()
        .copied()
        .find(|m| st.pos[*m as usize].is_none())
        .unwrap();
    st.place(mine, tile);
    std::sync::Arc::make_mut(&mut st.entities)[mine as usize].owner = Some(owner);
    mine
}

/// `MoveUnitStep` com minas inimigas (`steps/movement.py`): num caminho só, a mina é disparada
/// e sai do tabuleiro; havendo outro caminho, o ator escolhe (`MinePathChoiceStep`) entre passar
/// pela mina ou desviar; a mina do próprio time não dispara.
#[test]
fn enemy_mines_trigger_on_the_path_and_the_actor_chooses_between_paths() {
    let walk = |range: i32, mine_owner: u8, pick: Option<i64>| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 3);
        st.place(me, line[0]);
        st.place(brogan, g.board.py_order[0]);
        let mine = put_mine(&mut st, false, mine_owner, line[1]);
        st.ctx
            .set(Key::TargetHex, Val::Hex(g.board.tile(line[2]).hex));
        run(
            &g,
            &mut st,
            vec![Step::MoveUnit(goa2::engine::steps::movement::MoveUnit {
                range,
                ..Default::default()
            })],
        );
        let asked = st.request.as_ref().map(|r| (r.kind, r.options.len()));
        if let Some(i) = pick {
            submit_input(&mut st, Sel::Int(i)).unwrap();
            process_stack(&g, &mut st);
        }
        let on_board = st.pos[mine as usize].is_some();
        (asked, st.pos[me as usize] == Some(line[2]), on_board)
    };
    // Um caminho só (distância 2 em linha reta): a mina inimiga dispara e sai.
    assert_eq!(walk(2, 1, None), (None, true, false));
    // A mina de quem anda não dispara.
    assert_eq!(walk(2, 0, None), (None, true, true));
    // Com folga para desviar, o ator escolhe: uma opção passa pela mina, a outra não.
    let (asked, ..) = walk(4, 1, None);
    assert_eq!(asked, Some((ReqKind::SelectOption, 2)));
    let outcomes: Vec<bool> = (0..2).map(|i| walk(4, 1, Some(i)).2).collect();
    assert!(outcomes.contains(&true) && outcomes.contains(&false));
}

/// `PushUnitStep` com minas: o herói empurrado dispara as minas inimigas do meio do caminho; as
/// do fim saem dele (o empurrão pára antes e conta como colisão).
#[test]
fn push_triggers_mines_in_the_middle_and_stops_before_the_ones_at_the_end() {
    let push = |mine_at: usize| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let line = free_line(&g, &st, 5);
        st.place(me, line[0]);
        st.place(brogan, line[1]);
        let mine = put_mine(&mut st, false, 0, line[mine_at]);
        st.ctx.set(Key::VictimId, Val::Entity(brogan));
        run(
            &g,
            &mut st,
            vec![Step::PushUnit {
                target_key: Key::VictimId,
                distance_key: None,
                distance: 3,
                collision_key: Some(Key::PushCollision),
                source_key: None,
                ignore_obstacles: false,
            }],
        );
        let at = line
            .iter()
            .position(|t| st.pos[brogan as usize] == Some(*t));
        (
            at,
            st.ctx.get(Key::PushCollision).cloned(),
            st.pos[mine as usize].is_none(),
        )
    };
    assert_eq!(push(2), (Some(4), Some(Val::Bool(false)), true));
    assert_eq!(push(4), (Some(3), Some(Val::Bool(true)), false));
}

/// `DirectionalMoveUnitsStep` (Cold Snap, Snowstorm, Blizzard): os inimigos no raio andam uma casa
/// na direção, todos de uma vez (quem anda não bloqueia quem vem atrás); quem não pode andar
/// continua bloqueando e leva consigo quem está na frente dele.
#[test]
fn directional_move_units_shifts_the_enemies_together_and_blockers_hold() {
    let shift = |blocker: bool| {
        let (g, mut st) = game(&["Wasp"], &["Brogan"]);
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        // Um lacaio inimigo que não é pesado (o pesado com apoio é imune).
        let minion = st.minions[1]
            .iter()
            .copied()
            .find(|m| {
                matches!(
                    st.entities[*m as usize].kind,
                    EntityKind::Minion {
                        kind: MinionType::Melee,
                        ..
                    }
                )
            })
            .unwrap();
        assert_ne!(st.team_of(&g, minion), st.team_of(&g, me));
        let line = free_line(&g, &st, 5);
        let hex = |t: u16| g.board.tile(t).hex;
        let dir = hex(line[1]).direction_to(hex(line[2])).unwrap();
        st.place(me, if blocker { line[3] } else { line[0] });
        st.place(brogan, line[1]);
        st.place(minion, line[2]);
        st.ctx.set(Key::ColdSnapDirection, Val::Int(dir as i64));
        run(
            &g,
            &mut st,
            vec![Step::DirectionalMoveUnits {
                direction_key: Key::ColdSnapDirection,
                radius: 9,
            }],
        );
        let at = |e| line.iter().position(|t| st.pos[e as usize] == Some(*t));
        (at(brogan), at(minion))
    };
    // Os dois andam uma casa na direção, mesmo com um na frente do outro.
    assert_eq!(shift(false), (Some(2), Some(3)));
    // Com um aliado de quem age parado no destino do da frente, nenhum dos dois anda.
    assert_eq!(shift(true), (Some(1), Some(2)));
}

/// O Totem da Tali (`MINION_PROTECTION` com `sacrifice_origin_token`): o lacaio aliado ao lado
/// dele derrotado não sai do tabuleiro, e a ficha sai no lugar dele (com o efeito que ela leva).
#[test]
fn totem_sacrifices_itself_instead_of_the_defeated_minion() {
    use goa2::domain::state::TokenType;
    let (g, mut st) = game(&["Wasp"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let line = free_line(&g, &st, 3);
    let (minion, totem) = (
        st.minions[0][0],
        st.token_pool[TokenType::Totem as usize][0],
    );
    st.place(me, line[0]);
    st.place(totem, line[1]);
    st.place(minion, line[2]);
    let protection = ActiveEffect {
        source: me,
        is_active: true,
        token: Some(totem),
        sacrifice_origin_token: true,
        ..ActiveEffect::new(
            EffectType::MinionProtection,
            EffectScope {
                shape: Shape::Adjacent,
                range: 0,
                origin: Some(totem),
                affects: AffectsFilter::FriendlyUnits,
            },
            DurationType::Passive,
        )
    };
    create_effect(&g, &mut st, protection);
    assert_eq!(st.active_effects.len(), 1);
    run(&g, &mut st, vec![Step::defeat(minion, Some(brogan))]);
    assert!(st.pos[minion as usize].is_some(), "o lacaio fica");
    assert!(st.pos[totem as usize].is_none(), "o Totem sai");
    assert!(st.active_effects.is_empty(), "e leva o efeito");
    // Sem o Totem, a derrota vale.
    run(&g, &mut st, vec![Step::defeat(minion, Some(brogan))]);
    assert!(st.pos[minion as usize].is_none());
}

/// Hanu, linha Journey: o herói inimigo trocado fica imune a todos (os aliados dele também) neste
/// turno; Hanu não; e no fim do turno a troca de volta acontece sem olhar a imunidade.
#[test]
fn hanu_journey_immunizes_the_swapped_hero_and_swaps_back_at_end_of_turn() {
    let (g, mut st) = game(&["Hanu"], &["Brogan"]);
    let (hanu, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let journey = g.card_by_id("unexpected_journey").unwrap();
    let (hanu_at, brogan_at) = (st.pos[hanu as usize], st.pos[brogan as usize]);
    st.ctx.set(Key::JourneyEnemy, Val::Entity(brogan));
    run(
        &g,
        &mut st,
        vec![
            Step::SwapUnits {
                unit_a: UnitRef::Id(hanu),
                unit_b: UnitRef::Key(Key::JourneyEnemy),
            },
            Step::ScheduleJourneyReturn {
                enemy_key: Key::JourneyEnemy,
                move_after: false,
                card: journey,
            },
        ],
    );
    assert_eq!(
        (st.pos[hanu as usize], st.pos[brogan as usize]),
        (brogan_at, hanu_at)
    );
    // O imune é quem foi deslocado (`subject_id`), não quem criou o efeito.
    assert!(is_immune_to_actor(&g, &st, brogan, Some(hanu)));
    assert!(!is_immune_to_actor(&g, &st, hanu, Some(brogan)));
    assert_eq!(st.active_effects.len(), 2);
    assert_eq!(st.active_effects[0].protected_unit(), brogan);
    assert_eq!(st.active_effects[0].source, hanu);

    // Fim do turno: a troca de volta roda e os efeitos do turno saem.
    goa2::engine::phases::end_turn(&g, &mut st);
    process_stack(&g, &mut st);
    assert_eq!(
        (st.pos[hanu as usize], st.pos[brogan as usize]),
        (hanu_at, brogan_at)
    );
    assert!(st.active_effects.is_empty());
}

/// Hanu, Hurry Up!: a iniciativa impressa da carta ainda não resolvida vira 11 (os itens e outros
/// bônus continuam somando) até a carta mudar de estado; voltar a NÃO RESOLVIDA não a traz de volta.
#[test]
fn hanu_hurry_up_overrides_the_printed_initiative_until_the_card_changes_state() {
    use goa2::data::CardState;
    let (g, mut st) = game(&["Hanu"], &["Brogan"]);
    let (hanu, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let card = st.heroes[1].hand[0];
    st.heroes[1].hand.retain(|c| *c != card);
    st.heroes[1].current = Some(card);
    st.cards[card as usize].set_state(CardState::Unresolved);
    st.cards[card as usize].facedown = false;
    let printed = g.cards[card as usize].initiative as i32;
    let initiative = |st: &State| goa2::engine::rules::current_initiative(&g, st, card);
    assert_eq!(initiative(&st), printed);

    st.current_actor = Some(hanu);
    st.ctx.set(Key::HurryTarget, Val::Entity(brogan));
    let set = || Step::SetCardInitiative {
        hero_key: Key::HurryTarget,
        value: 11,
    };
    run(&g, &mut st, vec![set()]);
    assert_eq!(initiative(&st), 11);

    // Resolver a carta apaga o override; o estado volta a ser o impresso.
    st.cards[card as usize].set_state(CardState::Resolved);
    assert_eq!(initiative(&st), printed);
    st.cards[card as usize].set_state(CardState::Unresolved);
    assert_eq!(initiative(&st), printed, "o override não volta sozinho");

    // Carta que não está NÃO RESOLVIDA não recebe o override.
    st.cards[card as usize].set_state(CardState::Resolved);
    run(&g, &mut st, vec![set()]);
    assert_eq!(st.cards[card as usize].initiative_override, 0);
}

/// Hanu, The Ultimate Trick: com a ultimate (nível 8), o Hurry Up! cria um CONTROL_NEXT_ACTION e,
/// enquanto o alvo resolve a carta marcada, o pedido dele vai para o Hanu (`controlled_hero_id`).
#[test]
fn hanu_ultimate_remaps_the_requests_of_the_controlled_hero() {
    use goa2::data::CardState;
    let (g, mut st) = game(&["Hanu"], &["Brogan"]);
    let (hanu, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let card = st.heroes[1].hand[0];
    st.heroes[1].hand.retain(|c| *c != card);
    st.heroes[1].current = Some(card);
    st.cards[card as usize].set_state(CardState::Unresolved);
    st.current_actor = Some(hanu);
    st.ctx.set(Key::HurryTarget, Val::Entity(brogan));
    let control = || Step::ScheduleActionControl {
        hero_key: Key::HurryTarget,
    };

    // Sem o nível 8, nada acontece.
    run(&g, &mut st, vec![control()]);
    assert!(st.active_effects.is_empty());
    st.heroes[0].level = 8;
    run(&g, &mut st, vec![control()]);
    assert_eq!(st.active_effects.len(), 1);
    assert_eq!(st.active_effects[0].controlled_card, Some(card));

    // O alvo pede algo no próprio turno: quem responde é o Hanu.
    st.current_actor = Some(brogan);
    st.resolution_owner = Some(1);
    let pick = || Step::Select(Box::new(SelectStep::unit("Pick", Key::VictimId, vec![])));
    run(&g, &mut st, vec![pick()]);
    let request = st.request.clone().expect("pedido em aberto");
    assert_eq!(request.player, goa2::engine::Player::Hero(0));
    assert_eq!(request.controlled, Some(1));

    // Num turno que não é dele (a defesa que outro o faz jogar), ele responde sozinho.
    st.request = None;
    st.stack.clear();
    st.resolution_owner = Some(0);
    run(&g, &mut st, vec![pick()]);
    let request = st.request.clone().expect("pedido em aberto");
    assert_eq!(request.player, goa2::engine::Player::Hero(1));
    assert_eq!(request.controlled, None);
}

/// Emmitt, Alternative Timelines (nível 8): joga duas cartas por turno. A segunda é confirmada
/// depois da primeira (o planejamento dele fica aberto até ele fechar), o desfazer devolve a
/// segunda primeiro, e depois da revelação ele devolve uma das duas à mão antes de qualquer herói
/// agir.
#[test]
fn emmitt_ultimate_plans_two_cards_and_retrieves_one_after_the_reveal() {
    use goa2::domain::state::Phase;
    use goa2::engine::phases::{
        commit_card, finish_planning, planning_open_for_second_card, uncommit_card,
    };
    use goa2::error::InputError;
    let (g, mut st) = game(&["Emmitt"], &["Brogan"]);
    let (first, second, third) = (
        st.heroes[0].hand[0],
        st.heroes[0].hand[1],
        st.heroes[0].hand[2],
    );

    // Sem a ultimate, a segunda carta é recusada.
    commit_card(&g, &mut st, 0, first).unwrap();
    assert!(!planning_open_for_second_card(&g, &st, 0));
    assert_eq!(
        commit_card(&g, &mut st, 0, second),
        Err(InputError::AlreadyCommitted(0))
    );
    uncommit_card(&mut st, 0).unwrap();

    // Com ela, o planejamento dele fica aberto depois da primeira.
    st.heroes[0].level = 8;
    assert_eq!(
        finish_planning(&g, &mut st, 0),
        Err(InputError::FinishBeforeCommit(0))
    );
    commit_card(&g, &mut st, 0, first).unwrap();
    assert!(planning_open_for_second_card(&g, &st, 0));
    commit_card(&g, &mut st, 0, second).unwrap();
    assert!(!planning_open_for_second_card(&g, &st, 0));
    assert_eq!(
        commit_card(&g, &mut st, 0, third),
        Err(InputError::AlreadyCommittedTwo(0))
    );

    // Desfazer: a segunda volta primeiro, a primeira passa a ser a da vez de novo; o "terminei"
    // cai com o desfazer.
    assert_eq!(uncommit_card(&mut st, 0), Ok(second));
    assert_eq!(st.heroes[0].current, Some(first));
    assert!(planning_open_for_second_card(&g, &st, 0));
    finish_planning(&g, &mut st, 0).unwrap();
    assert!(!planning_open_for_second_card(&g, &st, 0));
    assert_eq!(
        commit_card(&g, &mut st, 0, second),
        Err(InputError::AlreadyFinishedPlanning(0))
    );
    assert_eq!(uncommit_card(&mut st, 0), Ok(first));
    assert!(!st.heroes[0].planning_done);
    assert!(st.pending_inputs.is_empty());

    // As duas de novo; o último herói a confirmar revela tudo.
    commit_card(&g, &mut st, 0, first).unwrap();
    commit_card(&g, &mut st, 0, second).unwrap();
    assert_eq!(st.phase, Phase::Planning);
    let brogan_card = st.heroes[1].hand[0];
    commit_card(&g, &mut st, 1, brogan_card).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.phase, Phase::Resolution);
    assert_eq!(st.heroes[0].extra, Some(second));
    let request = st.request.clone().expect("o Emmitt devolve uma carta");
    assert_eq!(request.kind, ReqKind::SelectCard);
    assert_eq!(request.player, goa2::engine::Player::Hero(0));
    assert_eq!(request.options, [Sel::Card(first), Sel::Card(second)]);

    // A carta devolvida volta à mão e a outra fica como a da vez.
    submit_input(&mut st, Sel::Card(second)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.heroes[0].hand.contains(&second));
    assert_eq!(st.heroes[0].extra, None);
    assert_eq!(st.heroes[0].current, Some(first));
}

/// Emmitt, Reverse Time: a inversão de iniciativa só vale no turno seguinte ao da carta e na mesma
/// rodada.
#[test]
fn emmitt_reverse_time_only_reverses_the_next_turn_of_the_same_round() {
    use goa2::engine::phases::initiative_is_reversed;
    let (g, mut st) = game(&["Emmitt"], &["Brogan"]);
    st.round = 2;
    st.turn = 2;
    let reverse = ActiveEffect {
        is_active: true,
        ..ActiveEffect::new(
            EffectType::ReversedInitiative,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::NextTurn,
        )
    };
    create_effect(&g, &mut st, reverse);
    assert!(!initiative_is_reversed(&st), "no turno da carta ainda não");
    st.turn = 3;
    assert!(initiative_is_reversed(&st));
    st.turn = 4;
    assert!(!initiative_is_reversed(&st), "dura só um turno");
    st.turn = 3;
    st.round = 3;
    assert!(
        !initiative_is_reversed(&st),
        "não passa de uma rodada para a outra"
    );
}

/// Emmitt, o instantâneo da virada do turno: `RemainedInPlace` e `HasTurnStartPosition` leem
/// `last_turn_positions`, e o `ResolveTurnStartHex` só devolve a casa se ela estiver livre.
#[test]
fn emmitt_turn_start_filters_read_the_snapshot_and_the_hex_must_be_free() {
    let (g, mut st) = game(&["Emmitt"], &["Brogan"]);
    let (emmitt, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let check = |st: &State, f: Filter, e: EntityId| f.bind(&g, st).check(&g, st, Cand::Entity(e));

    // Sem instantâneo, ninguém tem casa de início de turno.
    st.last_turn_positions = std::sync::Arc::new([]);
    assert!(!check(&st, Filter::HasTurnStartPosition, brogan));
    assert!(!check(&st, Filter::RemainedInPlace, brogan));

    st.last_turn_positions = st.pos.clone();
    assert!(check(&st, Filter::HasTurnStartPosition, brogan));
    assert!(check(&st, Filter::RemainedInPlace, brogan));

    // Saiu da casa (o outro herói é quem ocupa a casa dele agora): perdeu o "ficou no lugar", mas
    // ainda tem a casa de início do turno, que agora está ocupada.
    let (emmitt_at, brogan_at) = (st.pos[emmitt as usize], st.pos[brogan as usize]);
    st.remove(brogan);
    st.remove(emmitt);
    st.place(brogan, emmitt_at.unwrap());
    st.place(emmitt, brogan_at.unwrap());
    assert!(!check(&st, Filter::RemainedInPlace, brogan));
    assert!(check(&st, Filter::HasTurnStartPosition, brogan));

    // A casa de início de turno do Emmitt está ocupada pelo Brogan: o passo falha (e aborta a ação
    // se é obrigatório); com a casa livre, publica a casa.
    st.ctx.set(Key::BttfTarget, Val::Entity(emmitt));
    let resolve = || Step::ResolveTurnStartHex {
        unit_key: Key::BttfTarget,
        output_key: Key::BttfTargetHex,
    };
    run(&g, &mut st, vec![resolve()]);
    assert!(st.ctx.get(Key::BttfTargetHex).is_none());
    st.remove(brogan);
    run(&g, &mut st, vec![resolve()]);
    let Some(Val::Hex(h)) = st.ctx.get(Key::BttfTargetHex) else {
        panic!("a casa livre devia sair");
    };
    assert_eq!(g.board.tile_at(*h), emmitt_at);
}

/// NebKher, a topologia: a divisão separa os dois lados e deixa a linha passar; o isolamento é de
/// mão única (quem conjurou alcança todos, a linha alcança quem conjurou, os outros não).
#[test]
fn nebkher_topology_split_and_isolation_are_directional() {
    use goa2::domain::board::Hex;
    use goa2::engine::active::Axis;
    use goa2::engine::topology::{INF, are_connected, distance};

    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    let me = st.hero_entity(0);
    let at = |q, r| Hex { q, r };
    let effect = |effect_type: EffectType, value: i8, isolated: Option<Hex>| {
        let scope = EffectScope {
            shape: Shape::Global,
            range: 0,
            origin: Some(me),
            affects: AffectsFilter::AllUnits,
        };
        ActiveEffect {
            source: me,
            is_active: true,
            split_axis: Some(Axis::Q),
            split_value: value,
            isolated_hex: isolated,
            ..ActiveEffect::new(effect_type, scope, DurationType::ThisTurn)
        }
    };

    // Sem efeito, tudo se enxerga.
    assert!(are_connected(&g, &st, at(-3, 0), at(2, 0), &[]));

    // Divisão pela linha q = 0: os dois lados não se alcançam (nos dois sentidos), a linha alcança
    // os dois, e a distância entre lados é o infinito do Python.
    create_effect(&g, &mut st, effect(EffectType::TopologySplit, 0, None));
    assert!(!are_connected(&g, &st, at(-3, 0), at(2, 0), &[]));
    assert!(!are_connected(&g, &st, at(2, 0), at(-3, 0), &[]));
    assert!(are_connected(&g, &st, at(-3, 0), at(-1, 4), &[]));
    assert!(are_connected(&g, &st, at(0, 1), at(2, 0), &[]));
    assert!(are_connected(&g, &st, at(-3, 0), at(0, -2), &[]));
    assert_eq!(distance(&g, &st, at(-3, 0), at(2, 0), &[]), INF);
    assert_eq!(distance(&g, &st, at(-3, 0), at(0, 0), &[]), 3);

    // Isolamento de quem está em `home`, com a linha logo ao lado dele: quem conjurou ignora o
    // efeito.
    st.active_effects.clear();
    goa2::engine::active::sync_topology(&mut st);
    let home = g.board.tile(st.pos[me as usize].unwrap()).hex;
    let value = home.q + 1;
    create_effect(
        &g,
        &mut st,
        effect(EffectType::TopologyIsolation, value, Some(home)),
    );
    assert!(are_connected(&g, &st, home, at(value + 2, 0), &[]));
    // Ninguém alcança quem conjurou: nem do outro lado, nem do mesmo lado dele (a casa é a ilha)...
    assert!(!are_connected(&g, &st, at(value + 2, 0), home, &[]));
    assert!(!are_connected(&g, &st, at(home.q - 1, home.r), home, &[]));
    // ...só a linha da divisão alcança.
    assert!(are_connected(&g, &st, at(value, 0), home, &[]));
    // E a divisão continua valendo entre as outras casas.
    assert!(!are_connected(
        &g,
        &st,
        at(value + 2, 0),
        at(home.q - 2, 0),
        &[]
    ));
}

/// NebKher, Illusionary Force e Army: enquanto quem criou o efeito age, toda ficha de Illusion
/// conta como lacaio amigo corpo a corpo; para outro agindo, ou sem o efeito, não.
#[test]
fn nebkher_illusion_counts_as_a_friendly_minion_only_for_the_effect_owner() {
    use goa2::domain::state::TokenType;
    use goa2::engine::filters::UnitKind;

    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let token = (0..st.entities.len())
        .find(|&e| matches!(st.entities[e].kind, EntityKind::Token(TokenType::Illusion)))
        .unwrap() as EntityId;
    put_next_to(&g, &mut st, token, me);
    let is_friendly_minion = |st: &State| {
        [Filter::UnitType(UnitKind::Minion), Filter::friendly()]
            .into_iter()
            .all(|f| f.bind(&g, st).check(&g, st, Cand::Entity(token)))
    };
    assert!(!is_friendly_minion(&st), "sem o efeito é só uma ficha");

    let scope = EffectScope {
        shape: Shape::Global,
        range: 0,
        origin: Some(me),
        affects: AffectsFilter::AllUnits,
    };
    let illusion = ActiveEffect {
        source: me,
        is_active: true,
        ..ActiveEffect::new(
            EffectType::IllusionMinionEquivalence,
            scope,
            DurationType::ThisRound,
        )
    };
    create_effect(&g, &mut st, illusion);
    assert!(is_friendly_minion(&st), "quem criou o efeito age");
    st.current_actor = Some(brogan);
    assert!(
        !is_friendly_minion(&st),
        "o outro herói age: é só uma ficha"
    );
}

/// NebKher, Mind Grip: quem copia a carta é o `hero` do `build_steps`, e a passiva da ultimate
/// vale só se a ultimate dele é a da carta (`ultimate_card.id`), não qualquer ultimate. A caça em
/// escala achou a Mortimer: a NebKher no nível 8 copiava o `crowd_surf` com 5 voltas em vez de 3.
#[test]
fn copied_card_checks_the_performers_ultimate_by_id() {
    let (g, mut st) = game(&["Mortimer", "Ignatia"], &["NebKher"]);
    for h in 0..3 {
        st.heroes[h].level = 8;
    }
    let steps = |performer: u8, owner: usize, id: &str| {
        let card = card_by_effect(&g, owner, id);
        goa2::effects::get_steps(&g, &st, performer, card).len()
    };
    // Mortimer, Master of Puppets: o dono ganha as 5 voltas; a NebKher (ultimate diferente) não.
    assert!(steps(0, 0, "crowd_surf") > steps(2, 0, "crowd_surf"));
    // Ignatia, Chaos Incarnate: o dono ganha a repetição; a NebKher não.
    assert!(steps(1, 1, "playing_with_fire") > steps(2, 1, "playing_with_fire"));
}

/// NebKher, os dois filtros da Phantasmal Sentry e da Mind Grip: `AdjacentToToken` só vale com a
/// ficha a até `max_range` de quem age, e `HasPreviousSlotCard` só com carta na vaga anterior
/// (a mutação que ignora o alcance e a que conta uma vaga sem carta passam nas fixtures).
#[test]
fn nebkher_token_and_previous_slot_filters() {
    use goa2::domain::state::TokenType;

    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let token = (0..st.entities.len())
        .find(|&e| matches!(st.entities[e].kind, EntityKind::Token(TokenType::Illusion)))
        .unwrap() as EntityId;
    put_next_to(&g, &mut st, token, brogan);
    let check = |st: &State, f: Filter| f.bind(&g, st).check(&g, st, Cand::Entity(brogan));
    let adjacent = |max_range| Filter::AdjacentToToken {
        token_type: TokenType::Illusion,
        max_range,
    };
    // O Brogan está longe da NebKher: a ficha ao lado dele só vale com alcance de sobra.
    assert!(!check(&st, adjacent(1)));
    assert!(check(&st, adjacent(100)));
    // Sem ficha ao lado, não vale com alcance nenhum.
    st.remove(token);
    assert!(!check(&st, adjacent(100)));
    let _ = me;

    // A vaga anterior é a do turno `turn - 2` (de zero): sem vaga, ou com a vaga sem carta, não.
    let card = st.heroes[1].hand[0];
    st.turn = 1;
    st.heroes[1].played = vec![Some(card)];
    assert!(!check(&st, Filter::HasPreviousSlotCard));
    st.turn = 2;
    assert!(check(&st, Filter::HasPreviousSlotCard));
    st.heroes[1].played = vec![None];
    assert!(!check(&st, Filter::HasPreviousSlotCard));
    st.heroes[1].played = Vec::new();
    assert!(!check(&st, Filter::HasPreviousSlotCard));
}

// ---------------------------------------------------------------------------------------
// Gydion (lote 12): o livro de feitiços e as peças que ele trouxe
// ---------------------------------------------------------------------------------------

/// O feitiço do herói `hero` com este id.
fn spell(g: &Game, hero: usize, id: &str) -> u16 {
    g.heroes[hero]
        .spells
        .clone()
        .find(|&c| g.cards[c as usize].id == id)
        .unwrap()
}

/// Os nomes dos tipos dos eventos que saíram, na ordem, com o JSON de cada um.
fn event_log(g: &Game, st: &mut State) -> Vec<serde_json::Value> {
    let events = st.take_events();
    events
        .iter()
        .map(|e| goa2::domain::wire::event_json(g, st, e))
        .collect()
}

/// `PrepareSpellbookStep`: todo feitiço fora do livro volta virado para baixo, em ordem de id (o
/// evento lista os ids ordenados e quantos há no livro depois), e o efeito de um feitiço gasto
/// acaba junto com ele.
#[test]
fn prepare_spellbook_returns_every_spent_spell_facedown_in_id_order() {
    use goa2::data::CardState;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    // Todos os feitiços começam fora do livro, virados para cima.
    for c in g.heroes[0].spells.clone() {
        assert_eq!(st.cards[c as usize].state, CardState::OutsideSpellbook);
        assert!(!st.cards[c as usize].facedown);
    }
    // Um feitiço com efeito ativo (Shield): voltar ao livro o cancela.
    let shield = spell(&g, 0, "shield");
    let me = st.hero_entity(0);
    let effect = ActiveEffect {
        source: me,
        source_card: Some(shield),
        is_active: true,
        basic_attacks_only: true,
        ..ActiveEffect::new(
            EffectType::AttackImmunity,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisRound,
        )
    };
    create_effect(&g, &mut st, effect);
    assert_eq!(st.active_effects.len(), 1);

    run(&g, &mut st, vec![Step::PrepareSpellbook]);
    for c in g.heroes[0].spells.clone() {
        assert_eq!(st.cards[c as usize].state, CardState::Spellbook);
        assert!(st.cards[c as usize].facedown);
    }
    assert!(st.active_effects.is_empty());
    let events = event_log(&g, &mut st);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event_type"], "SPELLBOOK_PREPARED");
    assert_eq!(events[0]["actor_id"], g.heroes[0].id.as_str());
    let returned: Vec<&str> = events[0]["metadata"]["returned_spell_ids"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap())
        .collect();
    let mut sorted = returned.clone();
    sorted.sort_unstable();
    assert_eq!(returned, sorted);
    assert_eq!(returned.len(), 22);
    assert_eq!(events[0]["metadata"]["spellbook_count"], 22);

    // Com o livro cheio, repetir não devolve nada.
    run(&g, &mut st, vec![Step::PrepareSpellbook]);
    let events = event_log(&g, &mut st);
    assert_eq!(
        events[0]["metadata"]["returned_spell_ids"],
        serde_json::json!([])
    );
}

/// `CastSpellStep`: só os preparados e permitidos são oferecidos, e o ensaio tira o feitiço de
/// ataque sem alvo (a Magic Missile com o inimigo longe). Escolhido, o feitiço sai do livro virado
/// para cima, o evento `SPELL_CAST` sai e o menu da ação do feitiço abre para quem lança.
#[test]
fn cast_spell_offers_only_prepared_allowed_castable_spells() {
    use goa2::data::CardState;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    st.phase = goa2::domain::state::Phase::Resolution;
    let allowed = vec![
        spell(&g, 0, "magic_missile"),
        spell(&g, 0, "expeditious_retreat"),
        spell(&g, 0, "shocking_grasp"),
    ];
    let cast = || {
        Step::CastSpell(Box::new(goa2::engine::steps::spells::CastSpell {
            allowed: allowed.clone(),
            caster: 0,
        }))
    };
    // Sem feitiço preparado: nada a escolher, e a ação não aborta fora do ensaio.
    run(&g, &mut st, vec![cast()]);
    assert!(st.request.is_none() && st.stack.is_empty());

    run(&g, &mut st, vec![Step::PrepareSpellbook]);
    st.take_events();
    run(&g, &mut st, vec![cast()]);
    let request = st.request.clone().expect("pede o feitiço");
    assert_eq!(request.kind, ReqKind::SelectCard);
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        "Choose a prepared spell to cast"
    );
    // Os dois ataques não têm alvo (o Brogan está longe): só o movimento é oferecido.
    assert_eq!(
        request.options,
        vec![Sel::Card(spell(&g, 0, "expeditious_retreat"))]
    );

    let retreat = spell(&g, 0, "expeditious_retreat");
    submit_input(&mut st, Sel::Card(retreat)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(
        st.cards[retreat as usize].state,
        CardState::OutsideSpellbook
    );
    assert!(!st.cards[retreat as usize].facedown);
    let events = event_log(&g, &mut st);
    assert_eq!(events[0]["event_type"], "SPELL_CAST");
    assert_eq!(events[0]["metadata"]["spell_id"], "expeditious_retreat");
    assert_eq!(events[0]["metadata"]["owner_id"], g.heroes[0].id.as_str());
    assert_eq!(events[0]["metadata"]["caster_id"], g.heroes[0].id.as_str());
    // O menu do feitiço lançado: a ação primária (o movimento), mais as ações comuns da carta.
    let request = st.request.clone().expect("pede a ação do feitiço");
    assert_eq!(request.kind, ReqKind::ChooseAction);
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        "Choose an action to perform on Expeditious Retreat"
    );
    assert_eq!(request.options[0], Sel::Action(Action::Movement));
}

/// `WishSequenceStep`: conta cada Wish e só o terceiro dá a vitória ao time de quem lançou, depois
/// de o feitiço escolhido resolver. A sequência é fronteira de aborto de ação.
#[test]
fn wish_sequence_counts_each_cast_and_wins_on_the_third() {
    use goa2::domain::board::Team;
    use goa2::domain::state::Phase;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    st.phase = Phase::Resolution;
    let wish = || Step::WishSequence {
        caster: 0,
        started: false,
        required: 3,
        perform_wish_action: false,
    };
    assert!(wish().is_abort_boundary());

    // O primeiro: conta, não há outro feitiço preparado para escolher, e o jogo segue.
    run(&g, &mut st, vec![wish()]);
    assert_eq!(st.heroes[0].wish_cast_count, 1);
    assert_eq!((st.phase, st.winner), (Phase::Resolution, None));
    let events = event_log(&g, &mut st);
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["event_type"], "WISH_CAST_COUNT_CHANGED");
    assert_eq!(events[0]["metadata"]["count"], 1);
    assert_eq!(events[0]["metadata"]["required"], 3);

    st.heroes[0].wish_cast_count = 2;
    run(&g, &mut st, vec![wish()]);
    assert_eq!(st.heroes[0].wish_cast_count, 3);
    assert_eq!((st.phase, st.winner), (Phase::GameOver, Some(Team::Red)));
    let events = event_log(&g, &mut st);
    let names: Vec<_> = events
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["WISH_CAST_COUNT_CHANGED", "GAME_OVER"]);
    assert_eq!(events[1]["metadata"]["condition"], "WISH");
    assert_eq!(events[1]["metadata"]["winner"], "RED");
    assert_eq!(events[1]["metadata"]["winner_type"], "TEAM");
}

/// `RemovePreparedSpellsStep` (Find Familiar): tira até 3 feitiços preparados, um de cada vez, e
/// pode parar. Tirar não é lançar.
#[test]
fn remove_prepared_spells_takes_up_to_three_and_can_stop() {
    use goa2::data::CardState;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    run(&g, &mut st, vec![Step::PrepareSpellbook]);
    st.take_events();
    let remove = || Step::RemovePreparedSpells {
        caster: 0,
        max: 3,
        removed: Vec::new(),
    };
    run(&g, &mut st, vec![remove()]);
    let request = st.request.clone().unwrap();
    assert_eq!(
        request.prompt.render(&g, &st, &request.options),
        "Find Familiar: remove up to three other prepared spells (0/3)"
    );
    assert!(request.can_skip);
    assert_eq!(request.options.len(), 22);
    let (first, second) = (spell(&g, 0, "wish"), spell(&g, 0, "polymorph"));
    submit_input(&mut st, Sel::Card(first)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.cards[first as usize].state, CardState::OutsideSpellbook);
    assert!(!st.cards[first as usize].facedown);
    let request = st.request.clone().unwrap();
    assert_eq!(request.options.len(), 21);
    assert!(
        request
            .prompt
            .render(&g, &st, &request.options)
            .ends_with("(1/3)")
    );
    submit_input(&mut st, Sel::Card(second)).unwrap();
    process_stack(&g, &mut st);
    // Parar na terceira pergunta: o que foi tirado fica fora do livro, o resto fica.
    submit_input(&mut st, Sel::Choice(Choice::Skip)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(
        g.heroes[0]
            .spells
            .clone()
            .filter(|&c| st.cards[c as usize].state == CardState::OutsideSpellbook)
            .count(),
        2
    );
    let events = event_log(&g, &mut st);
    let names: Vec<_> = events
        .iter()
        .map(|e| e["event_type"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["SPELL_REMOVED_FROM_SPELLBOOK"; 2]);
    assert_eq!(events[0]["metadata"]["spell_id"], "wish");
}

/// `RestoreSpentLifeCounterStep` (Energy Drain): devolve vidas ao time de quem lançou, nunca
/// além das que ele tinha no começo.
#[test]
fn restore_spent_life_counter_stops_at_the_starting_supply() {
    use goa2::domain::board::Team;
    use goa2::domain::wire::Events;
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    st.events = Events::on();
    let red = Team::Red.index();
    let start = g.starting_lives;
    assert_eq!(st.lives[red], start);
    let restore = |amount| Step::RestoreSpentLifeCounter { hero: 0, amount };

    // Nada gasto: nada a devolver, e nenhum evento.
    run(&g, &mut st, vec![restore(1)]);
    assert_eq!(st.lives[red], start);
    assert!(st.take_events().is_empty());

    st.lives[red] = start - 2;
    run(&g, &mut st, vec![restore(1)]);
    assert_eq!(st.lives[red], start - 1);
    let events = event_log(&g, &mut st);
    assert_eq!(events[0]["event_type"], "LIFE_COUNTER_CHANGED");
    assert_eq!(events[0]["actor_id"], g.heroes[0].id.as_str());
    assert_eq!(events[0]["metadata"]["team"], "RED");
    assert_eq!(events[0]["metadata"]["change"], 1);
    assert_eq!(events[0]["metadata"]["remaining"], start - 1);
    assert_eq!(events[0]["metadata"]["reason"], "life_counter_restored");

    // Pedir mais do que falta devolve só o que falta.
    run(&g, &mut st, vec![restore(5)]);
    assert_eq!(st.lives[red], start);
    let events = event_log(&g, &mut st);
    assert_eq!(events[0]["metadata"]["change"], 1);
}

/// `CanBePlacedByActorFilter` (Banishment): só a prevenção de deslocamento que bloqueia `PLACE`
/// impede; sem ator o filtro deixa passar.
#[test]
fn can_be_placed_by_actor_follows_the_placement_prevention() {
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let passes = |st: &State| {
        Filter::CanBePlacedByActor
            .bind(&g, st)
            .check(&g, st, Cand::Entity(brogan))
    };
    assert!(passes(&st));
    let prevention = |blocks: &[goa2::engine::active::DisplacementType]| ActiveEffect {
        source: brogan,
        is_active: true,
        displacement_blocks: blocks.iter().copied().collect(),
        ..ActiveEffect::new(
            EffectType::PlacementPrevention,
            EffectScope {
                shape: Shape::Global,
                range: 0,
                origin: None,
                affects: AffectsFilter::AllUnits,
            },
            DurationType::ThisTurn,
        )
    };
    // Só o MOVE bloqueado: colocar ainda pode.
    create_effect(
        &g,
        &mut st,
        prevention(&[goa2::engine::active::DisplacementType::Move]),
    );
    assert!(passes(&st));
    // O PLACE bloqueado contra heróis inimigos de quem criou o efeito: o Gydion não coloca.
    st.active_effects.clear();
    create_effect(
        &g,
        &mut st,
        prevention(&[goa2::engine::active::DisplacementType::Place]),
    );
    assert!(!passes(&st));
    // Sem ninguém agindo, passa.
    st.current_actor = None;
    assert!(passes(&st));
    st.current_actor = Some(me);
    assert!(!passes(&st));
}

/// `ForceDiscardStep(card_is_basic=...)` (Energy Drain e Cloud Kill): a vítima só escolhe entre
/// as cartas da mão que passam na restrição; sem nenhuma, está a salvo.
#[test]
fn force_discard_kind_only_offers_the_matching_hand_cards() {
    let (g, mut st) = game(&["Gydion"], &["Brogan"]);
    let brogan = st.hero_entity(1);
    st.ctx.set(Key::CloudKillVictim, Val::Entity(brogan));
    let basic = |c: u16| goa2::engine::rules::is_basic(&g, c);
    let hand = st.heroes[1].hand.clone();
    assert!(hand.iter().any(|&c| basic(c)) && hand.iter().any(|&c| !basic(c)));

    for want_basic in [true, false] {
        run(
            &g,
            &mut st,
            vec![Step::ForceDiscardKind {
                victim_key: Key::CloudKillVictim,
                basic: want_basic,
            }],
        );
        let request = st.request.clone().expect("a vítima escolhe");
        assert_eq!(request.player, goa2::engine::Player::Hero(1));
        let expected: Vec<Sel> = hand
            .iter()
            .filter(|&&c| basic(c) == want_basic)
            .map(|&c| Sel::Card(c))
            .collect();
        assert_eq!(request.options, expected);
        // Responde e deixa a cópia seguir: a carta vai para o descarte.
        let Sel::Card(chosen) = request.options[0] else {
            unreachable!()
        };
        submit_input(&mut st, request.options[0]).unwrap();
        process_stack(&g, &mut st);
        assert!(st.heroes[1].discard.contains(&chosen));
        st.heroes[1].discard.clear();
        st.heroes[1].hand = hand.clone();
    }

    // Sem carta que passe: a vítima está a salvo.
    st.heroes[1].hand.retain(|&c| !basic(c));
    run(
        &g,
        &mut st,
        vec![Step::ForceDiscardKind {
            victim_key: Key::CloudKillVictim,
            basic: true,
        }],
    );
    assert!(st.request.is_none());
}

/// O herói de várias peças (Razzle): a partida cria as peças à parte, só a primeira entra no
/// tabuleiro (no nascimento) e o herói nunca está nele; a posição do herói é a da peça que age.
#[test]
fn multi_piece_hero_starts_with_one_piece_and_acts_through_the_bound_piece() {
    let (g, mut st) = game(&["Razzle"], &["Brogan"]);
    let razzle = st.hero_entity(0);
    assert_eq!(g.heroes[0].pieces.len(), 4, "piece_supply");
    assert_eq!(
        st.pos[razzle as usize], None,
        "o herói nunca está no tabuleiro"
    );
    let on_board = st.piece_ids(&g, 0);
    assert_eq!(on_board, vec![g.heroes[0].pieces[0]]);
    assert!(st.has_board_presence(&g, 0));
    assert_eq!(
        g.entity_py_id(&st.entities[on_board[0] as usize]),
        "hero_razzle_piece_1"
    );
    // Sem peça ligada o herói não tem casa; ligada, vale a casa da peça (e só a do dono).
    assert_eq!(st.hero_pos(0), None);
    st.set_acting_piece(Some(on_board[0]));
    assert_eq!(st.hero_pos(0), st.pos[on_board[0] as usize]);
    assert_eq!(st.board_actor(razzle), on_board[0]);
    let brogan = st.hero_entity(1);
    assert_eq!(st.board_actor(brogan), brogan);
    assert_eq!(st.hero_pos(1), st.pos[brogan as usize]);
}

/// Derrotar qualquer peça derrota o herói: todas saem do tabuleiro.
#[test]
fn defeating_one_piece_removes_every_piece_of_the_hero() {
    let (g, mut st) = game(&["Razzle"], &["Brogan"]);
    let first = g.heroes[0].pieces[0];
    let second = g.heroes[0].pieces[1];
    put_next_to(&g, &mut st, second, first);
    assert_eq!(st.piece_ids(&g, 0).len(), 2);
    let brogan = st.hero_entity(1);
    run(&g, &mut st, vec![Step::defeat(second, Some(brogan))]);
    assert!(st.piece_ids(&g, 0).is_empty());
    assert!(!st.has_board_presence(&g, 0));
}

/// As peças e o herói são o mesmo jogador: nenhuma é imune às ações dele, mesmo com o efeito
/// de imunidade contra inimigos sobre a peça; o inimigo é barrado.
#[test]
fn pieces_are_never_immune_to_their_own_hero() {
    let (g, mut st) = game(&["Razzle"], &["Brogan"]);
    let (razzle, brogan) = (st.hero_entity(0), st.hero_entity(1));
    let piece = g.heroes[0].pieces[0];
    let scope = EffectScope {
        shape: Shape::Point,
        range: 0,
        origin: Some(piece),
        affects: AffectsFilter::SelfOnly,
    };
    let effect = ActiveEffect {
        source: brogan,
        subject: Some(piece),
        is_active: true,
        ..ActiveEffect::new(
            EffectType::ImmunityEnemyActions,
            scope,
            DurationType::ThisTurn,
        )
    };
    create_effect(&g, &mut st, effect);
    assert!(is_immune_to_actor(&g, &st, piece, Some(brogan)));
    assert!(!is_immune_to_actor(&g, &st, piece, Some(razzle)));
    assert!(!is_immune_to_actor(&g, &st, piece, Some(piece)));
}

/// Posições iniciais: o herói de várias peças só pode mudar de lugar com exatamente uma peça no
/// tabuleiro (`len(get_piece_ids) == 1`).
#[test]
fn starting_positions_need_exactly_one_piece_on_the_board() {
    let (g, mut st) = game(&["Razzle"], &["Brogan"]);
    st.phase = goa2::domain::state::Phase::Planning;
    st.round = 1;
    st.turn = 1;
    let view = |st: &State| goa2::engine::starting_positions::position_view(&g, st, 0, &[]);
    let one = view(&st).expect("uma peça: pode mudar de lugar");
    assert!(!one["destinations"].as_array().unwrap().is_empty());
    let (first, second) = (g.heroes[0].pieces[0], g.heroes[0].pieces[1]);
    put_next_to(&g, &mut st, second, first);
    assert!(view(&st).is_none(), "duas peças: sem mudança de posição");
    st.remove(first);
    st.remove(second);
    assert!(view(&st).is_none(), "nenhuma peça: sem mudança de posição");
}
