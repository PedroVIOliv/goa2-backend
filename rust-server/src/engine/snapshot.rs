//! Pontos de retomada: o `State` a partir da foto que o gravador do Python escreve
//! (`tools/conferencia/trace_games.py: snapshot`). Com eles cada trecho de uma partida gravada
//! é conferido sozinho, sem precisar que tudo antes dele já esteja portado.

use crate::data::{CardState, Color, Stat};
use crate::domain::board::{Hex, MinionType, Team};
use crate::domain::state::{
    CardGuess, CardId, CardInst, Entity, EntityId, EntityKind, Game, GuessAttempt, HeroState,
    Marker, MarkerOrder, MarkerType, Phase, State, TOKEN_SUPPLY, TokenType,
};
use crate::engine::active::{ActiveEffect, Axis, EffectScope, EffectType};
use crate::engine::context::{Key, Val};
use serde_json::Value;
use std::collections::HashMap;

fn team(v: &Value) -> Team {
    match v.as_str().unwrap() {
        "RED" => Team::Red,
        "BLUE" => Team::Blue,
        t => panic!("time {t}"),
    }
}

fn phase(v: &Value) -> Phase {
    let all = [
        Phase::Setup,
        Phase::Planning,
        Phase::Revelation,
        Phase::Resolution,
        Phase::Cleanup,
        Phase::LevelUp,
        Phase::GameOver,
    ];
    *all.iter()
        .find(|p| p.name() == v.as_str().unwrap())
        .unwrap_or_else(|| panic!("fase {v}"))
}

fn minion_type(v: &Value) -> MinionType {
    match v.as_str().unwrap() {
        "MELEE" => MinionType::Melee,
        "RANGED" => MinionType::Ranged,
        "HEAVY" => MinionType::Heavy,
        t => panic!("lacaio {t}"),
    }
}

fn int(v: &Value) -> i64 {
    v.as_i64().unwrap_or_else(|| panic!("número: {v}"))
}

/// O N do id `prefixo_N`.
fn num(id: &str) -> u16 {
    id.rsplit('_')
        .next()
        .unwrap()
        .parse()
        .unwrap_or_else(|_| panic!("id {id}"))
}

/// O estado no ponto gravado. `Err` diz o que a foto tem e o `State` não representa
/// (efeito ativo, marcador...): o ponto é pulado, nunca adivinhado. Foto malformada é pânico.
pub fn load(game: &Game, snap: &Value) -> Result<State, String> {
    // O gravador marca o que o Rust já sabe carregar: só o contexto de `saved_actor_id` (o
    // `save_key` padrão do `SetActorStep`, que ninguém lê e o Rust não guarda) e de
    // `rollback_reanchor_pending` (que só recebe `True`), e os passos de encerramento
    // (refeitos pela carta, abaixo).
    let (mut reanchor, mut finishing) = (false, false);
    let mut unsupported: Vec<&str> = Vec::new();
    for u in snap["unsupported"].as_array().unwrap() {
        let u = u.as_str().unwrap();
        if let Some(keys) = u.strip_prefix("contexto: ")
            && keys
                .split(',')
                .all(|k| matches!(k, "saved_actor_id" | "rollback_reanchor_pending"))
        {
            reanchor = keys.split(',').any(|k| k == "rollback_reanchor_pending");
        } else if u == "efeito ativo delayed_trigger: finishing_steps"
            || u == "efeito ativo after_cards_played_trigger: finishing_steps"
        {
            finishing = true;
        } else {
            unsupported.push(u);
        }
    }
    if !unsupported.is_empty() {
        return Err(unsupported.join("; "));
    }

    // Entidades como em `create_game`: os heróis na ordem do jogo, depois fichas e lacaios
    // na ordem dos números (a ordem em que o Python os criou).
    let mut entities: Vec<Entity> = (0..game.heroes.len())
        .map(|h| Entity::new(EntityKind::Hero(h as u8), 0))
        .collect();
    // As peças do herói de várias peças, também como em `create_game` (logo depois dos heróis).
    for (h, gh) in game.heroes.iter().enumerate() {
        for n in 1..=gh.pieces.len() {
            entities.push(Entity::new(
                EntityKind::HeroPiece { hero: h as u8 },
                n as u16,
            ));
        }
    }
    // A Turret, fora do tabuleiro (a foto com ela registrada é pulada: `entidade trinkets_turret`).
    if game.has_turret() {
        entities.push(Entity::new(EntityKind::Turret, 0));
    }
    let mut others: Vec<(u16, EntityKind)> = Vec::new();
    for (ti, (_, _, name)) in TOKEN_SUPPLY.iter().enumerate() {
        for id in snap["tokens"][*name].as_array().unwrap() {
            others.push((
                num(id.as_str().unwrap()),
                EntityKind::Token(TOKEN_SUPPLY[ti].0),
            ));
        }
    }
    for (color, list) in snap["minions"].as_object().unwrap() {
        for m in list.as_array().unwrap() {
            let lane = game
                .board
                .lanes
                .iter()
                .position(|l| l.id == m[2].as_str().unwrap())
                .unwrap() as u8;
            let kind = EntityKind::Minion {
                team: team(&Value::String(color.clone())),
                kind: minion_type(&m[1]),
                lane,
            };
            others.push((num(m[0].as_str().unwrap()), kind));
        }
    }
    others.sort_by_key(|o| o.0);
    entities.extend(others.iter().map(|&(num, kind)| Entity::new(kind, num)));
    let ids: HashMap<String, EntityId> = entities
        .iter()
        .enumerate()
        .map(|(i, e)| (game.entity_py_id(e), i as EntityId))
        .collect();
    assert_eq!(ids.len(), entities.len(), "id de entidade repetido");
    let entity = |v: &Value| -> EntityId {
        *ids.get(v.as_str().unwrap())
            .unwrap_or_else(|| panic!("entidade {v}"))
    };
    let hero = |v: &Value| -> u8 {
        game.heroes
            .iter()
            .position(|h| h.id == v.as_str().unwrap())
            .unwrap_or_else(|| panic!("herói {v}")) as u8
    };
    let cards: HashMap<&str, CardId> = game
        .cards
        .iter()
        .enumerate()
        .map(|(i, c)| (c.id.as_str(), i as CardId))
        .collect();
    let card = |v: &Value| -> CardId {
        *cards
            .get(v.as_str().unwrap())
            .unwrap_or_else(|| panic!("carta {v}"))
    };
    let opt_card = |v: &Value| if v.is_null() { None } else { Some(card(v)) };
    let tile = |v: &Value| {
        game.board
            .tile_at(Hex {
                q: int(&v[0]) as i8,
                r: int(&v[1]) as i8,
            })
            .unwrap_or_else(|| panic!("casa {v}"))
    };
    let positions = |v: &Value| {
        let mut pos = vec![None; entities.len()];
        for (id, h) in v.as_object().unwrap() {
            pos[entity(&Value::String(id.clone())) as usize] = Some(tile(h));
        }
        pos
    };

    let mut minions = [Vec::new(), Vec::new()];
    for (color, list) in snap["minions"].as_object().unwrap() {
        minions[team(&Value::String(color.clone())).index()] = list
            .as_array()
            .unwrap()
            .iter()
            .map(|m| entity(&m[0]))
            .collect();
    }
    let token_pool: Vec<Vec<EntityId>> = TOKEN_SUPPLY
        .iter()
        .map(|(_, _, name)| {
            snap["tokens"][*name]
                .as_array()
                .unwrap()
                .iter()
                .map(entity)
                .collect()
        })
        .collect();

    let heroes: Vec<HeroState> = game
        .heroes
        .iter()
        .enumerate()
        .map(|(i, gh)| {
            let h = &snap["heroes"][&gh.id];
            let list = |k: &str| {
                h[k].as_array()
                    .unwrap()
                    .iter()
                    .map(card)
                    .collect::<Vec<_>>()
            };
            HeroState {
                entity: i as EntityId,
                hand: list("hand"),
                discard: list("discard"),
                played: h["played"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(opt_card)
                    .collect(),
                current: opt_card(&h["current"]),
                gold: int(&h["gold"]) as u16,
                level: int(&h["level"]) as u8,
                items: h["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| {
                        (
                            serde_json::from_value::<Stat>(p[0].clone()).unwrap(),
                            int(&p[1]) as i8,
                        )
                    })
                    .collect(),
                resolved_turn_count: int(&h["resolved_turn_count"]) as u8,
                rune_slots: h["rune_slots"].as_array().map(|slots| {
                    std::array::from_fn(|i| {
                        crate::data::Rune::from_name(slots[i].as_str().unwrap()).unwrap()
                    })
                }),
                extra: None,
                pending_second: None,
                planning_done: false,
                turn_discards: Vec::new(),
                revealed: Vec::new(),
                // Fotos de antes do Gydion não têm o campo: zero.
                wish_cast_count: h["wish_cast_count"].as_u64().unwrap_or(0) as u8,
            }
        })
        .collect();

    let card_states = game
        .cards
        .iter()
        .map(|c| {
            let v = &snap["cards"][&c.id];
            CardInst {
                state: serde_json::from_value::<CardState>(v[0].clone()).unwrap(),
                facedown: v[1].as_bool().unwrap(),
                played_this_round: v[2].as_bool().unwrap(),
                passive_uses_this_turn: int(&v[3]) as u8,
                initiative_override: v.get(4).map_or(0, |o| int(o) as u8),
            }
        })
        .collect();

    let lanes = &game.board.lanes;
    let mut st = State {
        phase: phase(&snap["phase"]),
        round: int(&snap["round"]) as u16,
        turn: int(&snap["turn"]) as u8,
        tie_breaker: team(&snap["tie"]),
        lives: [
            int(&snap["lives"]["RED"]) as u8,
            int(&snap["lives"]["BLUE"]) as u8,
        ],
        waves: lanes
            .iter()
            .map(|l| int(&snap["wave"][&l.id]) as u8)
            .collect(),
        battle_zones: lanes
            .iter()
            .map(|l| {
                game.board
                    .zone_index(snap["bz"][&l.id].as_str().unwrap())
                    .unwrap()
            })
            .collect(),
        next_entity_id: int(&snap["next_entity_id"]) as u16,
        pos: std::sync::Arc::new([]),
        occupant: vec![None; game.board.tiles.len()].into(),
        heroes: heroes.into(),
        cards: card_states,
        minions: std::sync::Arc::new(minions),
        token_pool: token_pool.into(),
        last_turn_positions: positions(&snap["last_loc"]).into(),
        stack: Vec::new(),
        ctx: Default::default(),
        acting: None,
        request: None,
        pending_inputs: snap["pending_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (hero(&p[0]), opt_card(&p[1])))
            .collect(),
        unresolved: snap["unresolved"]
            .as_array()
            .unwrap()
            .iter()
            .map(hero)
            .collect(),
        current_actor: snap["current_actor"]
            .as_str()
            .map(|_| entity(&snap["current_actor"])),
        resolution_owner: snap["resolution_owner"]
            .as_str()
            .map(|_| hero(&snap["resolution_owner"])),
        active_effects: snap["effects"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| active_effect(v, &entity, &card))
            .collect(),
        topology: false,
        multi_piece: game.heroes.iter().any(|h| !h.pieces.is_empty()),
        probe_depth: 0,
        markers: markers(&snap["markers"], &entity),
        marker_order: marker_order(&snap["marker_order"]),
        card_guess: card_guess(&snap["card_guess"], &hero, &entity, &card),
        heroes_defeated_this_round: snap["defeated_this_round"]
            .as_array()
            .unwrap()
            .iter()
            .map(hero)
            .collect(),
        winner: snap["winner"].as_str().map(|_| team(&snap["winner"])),
        individual_winner: None,
        entities: std::sync::Arc::new([]),
        pending_upgrades: Vec::new(),
        upgrade_reveal: None,
        events: Default::default(),
    };
    // Na ordem do dicionário `entity_locations` do Python (`State::board_order`).
    let placed: Vec<(EntityId, crate::domain::board::TileId)> = snap["loc"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(id, h)| (entity(&Value::String(id.clone())), tile(h)))
        .collect();
    crate::engine::active::sync_topology(&mut st);
    st.pos = vec![None; entities.len()].into();
    st.entities = entities.into();
    for (e, t) in placed {
        st.place(e, t);
    }
    if reanchor {
        st.ctx.set(Key::RollbackReanchorPending, Val::Bool(true));
    }
    load_tokens(snap, &mut st, &entity, &hero)?;
    // A Turret registrada: o dono (`Turret.owner_id`); sem registro, fica como veio, sem dono.
    if let Some(turret) = snap["turret"].as_object().and_then(|t| t.iter().next())
        && let Some(e) = st.turret()
    {
        std::sync::Arc::make_mut(&mut st.entities)[e as usize].owner =
            turret.1.as_str().map(|_| hero(turret.1));
    }
    if finishing {
        rebuild_finishing_steps(game, &mut st)?;
    }
    Ok(st)
}

/// `token_state`: por ficha, `[dono, imune, virada, atravessável]` (`owner_id`,
/// `is_immune_to_enemy_actions`, `is_facedown`, `is_passable`). Sem ele, a foto com ficha no
/// tabuleiro é pulada. A mina é sempre virada e atravessável (o tipo diz); nenhuma outra ficha é.
fn load_tokens(
    snap: &Value,
    st: &mut State,
    entity: &dyn Fn(&Value) -> EntityId,
    hero: &dyn Fn(&Value) -> u8,
) -> Result<(), String> {
    let Some(tokens) = snap.get("token_state").and_then(Value::as_object) else {
        let on_board = (0..st.entities.len())
            .any(|e| st.pos[e].is_some() && matches!(st.entities[e].kind, EntityKind::Token(_)));
        return if on_board {
            Err("ficha no tabuleiro sem estado na foto".into())
        } else {
            Ok(())
        };
    };
    for (id, v) in tokens {
        let e = entity(&Value::String(id.clone())) as usize;
        // Só a mina é virada e atravessável (`setup.py`), e sempre: o tipo diz.
        let mine = matches!(
            st.entities[e].kind,
            EntityKind::Token(TokenType::MineBlast | TokenType::MineDud)
        );
        if st.pos[e].is_some()
            && (v[2].as_bool().unwrap() != mine || v[3].as_bool().unwrap() != mine)
        {
            return Err(format!("ficha {id} virada ou atravessável"));
        }
        let e = &mut std::sync::Arc::make_mut(&mut st.entities)[e];
        e.owner = v[0].as_str().map(|_| hero(&v[0]));
        e.immune = v[1].as_bool().unwrap();
    }
    Ok(())
}

/// A foto não traz os `finishing_steps` (são passos do Python): o gatilho do fim do turno ou da
/// rodada os refaz pela carta que o criou, como na criação.
// ponytail: os valores da carta são os de agora, não os da criação; nenhum herói portado monta
// passos de encerramento com eles. Se um montar, a foto precisa trazer os passos.
fn rebuild_finishing_steps(game: &Game, st: &mut State) -> Result<(), String> {
    for i in 0..st.active_effects.len() {
        let e = &st.active_effects[i];
        let (effect_type, named, source) = (e.effect_type, e.named_color, e.source);
        if !matches!(
            effect_type,
            EffectType::DelayedTrigger | EffectType::AfterCardsPlayedTrigger
        ) {
            continue;
        }
        let mut steps = e
            .source_card
            // Os passos levam o herói que jogou a carta (`hero` do `build_steps`): quem copiou,
            // se a Mind Grip da NebKher a fez, e não o dono dela.
            .and_then(|c| Some((st.hero_of(source).or_else(|| game.card_owner(c))?, c)))
            .and_then(|(h, c)| crate::effects::finishing_steps_of(game, st, h, c, effect_type))
            .ok_or("efeito ativo delayed_trigger: finishing_steps")?;
        // A cor nomeada entra nos passos como na criação (`CreateEffectStep`).
        if let Some(color) = named {
            crate::engine::active::resolve_named_color(&mut steps, color);
        }
        st.active_effects[i].finishing_steps = steps;
    }
    Ok(())
}

/// `markers`: os marcadores colocados, `[alvo, valor, quem colocou]` por tipo (foto sem a chave:
/// nenhum).
fn markers(v: &Value, entity: &dyn Fn(&Value) -> EntityId) -> [Option<Marker>; 3] {
    let mut out = [None; 3];
    for t in [MarkerType::Venom, MarkerType::Poison, MarkerType::Bounty] {
        if let Some(m) = v.get(t.name()) {
            out[t as usize] = Some(Marker {
                target: entity(&m[0]),
                value: int(&m[1]) as i8,
                source: Some(entity(&m[2])),
            });
        }
    }
    out
}

/// `marker_order`: os tipos de marcador já colocados alguma vez, na ordem (foto sem a chave: nenhum).
fn marker_order(v: &Value) -> MarkerOrder {
    let mut order = MarkerOrder::default();
    for name in v.as_array().map(Vec::as_slice).unwrap_or_default() {
        if let Some(marker) = [MarkerType::Venom, MarkerType::Poison, MarkerType::Bounty]
            .into_iter()
            .find(|m| Some(m.name()) == name.as_str())
        {
            order.insert(marker);
        }
    }
    order
}

/// `card_guess` (`GameState.card_guess`): quem adivinha e as tentativas.
fn card_guess(
    v: &Value,
    hero: &dyn Fn(&Value) -> u8,
    entity: &dyn Fn(&Value) -> EntityId,
    card: &dyn Fn(&Value) -> CardId,
) -> Option<Box<CardGuess>> {
    if v.is_null() {
        return None;
    }
    let color = |v: &Value| v.as_str().and_then(Color::from_name);
    let attempts = v["attempts"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|a| GuessAttempt {
            attempt: int(&a["attempt"]) as u8,
            victim: entity(&a["victim_id"]),
            card: card(&a["card_id"]),
            guessed: color(&a["guessed_color"]),
            actual: color(&a["actual_color"]),
            correct: a["correct"].as_bool(),
        })
        .collect();
    Some(Box::new(CardGuess {
        guesser: hero(&v["guesser_id"]),
        attempts,
    }))
}

fn de<T: serde::de::DeserializeOwned>(v: &Value, k: &str) -> T {
    serde_json::from_value(v[k].clone()).unwrap_or_else(|e| panic!("efeito ativo, {k}: {e}"))
}

/// Um efeito ativo da foto (os campos de `EFFECT_FIELDS` em `trace_games.py`).
fn active_effect(
    v: &Value,
    entity: &dyn Fn(&Value) -> EntityId,
    card: &dyn Fn(&Value) -> CardId,
) -> ActiveEffect {
    let opt = |v: &Value, f: &dyn Fn(&Value) -> u16| if v.is_null() { None } else { Some(f(v)) };
    let s = &v["scope"];
    ActiveEffect {
        id: num(v["id"].as_str().unwrap()),
        source: entity(&v["source_id"]),
        source_card: opt(&v["source_card_id"], card),
        effect_type: de(v, "effect_type"),
        scope: EffectScope {
            shape: de(s, "shape"),
            range: de(s, "range"),
            origin: opt(&s["origin_id"], entity),
            affects: de(s, "affects"),
        },
        restrictions: de::<Vec<crate::data::Action>>(v, "restrictions")
            .into_iter()
            .collect(),
        displacement_blocks: de::<Vec<crate::engine::active::DisplacementType>>(
            v,
            "displacement_blocks",
        )
        .into_iter()
        .collect(),
        except_card_colors: de::<Vec<crate::data::Color>>(v, "except_card_colors")
            .into_iter()
            .collect(),
        except_attackers: v["except_attacker_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(entity)
            .collect(),
        basic_attacks_only: de(v, "basic_attacks_only"),
        non_basic_attacks_only: de(v, "non_basic_attacks_only"),
        stat_type: de(v, "stat_type"),
        stat_value: de(v, "stat_value"),
        apply_stat_value_only_if_result_at_least: de(v, "apply_stat_value_only_if_result_at_least"),
        max_value: de(v, "max_value"),
        limit_actions_only: de(v, "limit_actions_only"),
        duration: de(v, "duration"),
        created_at_turn: de(v, "created_at_turn"),
        created_at_round: de(v, "created_at_round"),
        is_active: de(v, "is_active"),
        blocks_enemy_actors: de(v, "blocks_enemy_actors"),
        blocks_friendly_actors: de(v, "blocks_friendly_actors"),
        blocks_self: de(v, "blocks_self"),
        origin_action_type: de(v, "origin_action_type"),
        origin_attack_is_basic: de(v, "origin_attack_is_basic"),
        allowed_discard_colors: de::<Vec<crate::data::Color>>(v, "allowed_discard_colors")
            .into_iter()
            .collect(),
        protected_minion_types: v["protected_minion_types"]
            .as_array()
            .unwrap()
            .iter()
            .map(minion_type)
            .collect(),
        // `EFFECT_UNMODELED`: a foto com barreira ativa ou passos de encerramento é pulada,
        // então aqui é sempre o padrão.
        barrier_radius: 0,
        barrier_origin: None,
        finishing_steps: Vec::new(),
        grants_pass_through_obstacles: v["grants_pass_through_obstacles"]
            .as_bool()
            .unwrap_or(false),
        discard_or_defeat: v["discard_or_defeat"].as_bool().unwrap_or(false),
        token: opt(&v["token_id"], entity),
        origin_hex: None,
        sacrifice_origin_token: v["sacrifice_origin_token"].as_bool().unwrap_or(false),
        subject: opt(&v["subject_id"], entity),
        controlled_card: opt(&v["controlled_card_id"], card),
        // As fotos gravadas antes da NebKher não trazem os quatro campos: o padrão do Python.
        split_axis: v["split_axis"].as_str().map(|a| match a {
            "q" => Axis::Q,
            "r" => Axis::R,
            _ => Axis::S,
        }),
        split_value: v["split_value"]
            .as_i64()
            .and_then(|n| i8::try_from(n).ok())
            .unwrap_or(0),
        isolated_hex: v["isolated_hex"].as_object().map(|h| Hex {
            q: h["q"]
                .as_i64()
                .and_then(|n| i8::try_from(n).ok())
                .unwrap_or(0),
            r: h["r"]
                .as_i64()
                .and_then(|n| i8::try_from(n).ok())
                .unwrap_or(0),
        }),
        named_color: if v["named_color"].is_null() {
            None
        } else {
            de(v, "named_color")
        },
    }
}
