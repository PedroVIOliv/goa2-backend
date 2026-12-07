//! Pontos de retomada: o `State` a partir da foto que o gravador do Python escreve
//! (`tools/conferencia/trace_games.py: snapshot`). Com eles cada trecho de uma partida gravada
//! é conferido sozinho, sem precisar que tudo antes dele já esteja portado.

use crate::board::{Hex, MinionType, Team};
use crate::data::{CardState, Stat};
use crate::state::{CardId, CardInst, Entity, EntityId, EntityKind, Game, HeroState, Phase, State, TOKEN_SUPPLY};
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
    let all = [Phase::Setup, Phase::Planning, Phase::Revelation, Phase::Resolution, Phase::Cleanup, Phase::LevelUp, Phase::GameOver];
    *all.iter().find(|p| p.name() == v.as_str().unwrap()).unwrap_or_else(|| panic!("fase {v}"))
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
    id.rsplit('_').next().unwrap().parse().unwrap_or_else(|_| panic!("id {id}"))
}

/// O estado no ponto gravado. `Err` diz o que a foto tem e o `State` não representa
/// (efeito ativo, marcador...): o ponto é pulado, nunca adivinhado. Foto malformada é pânico.
pub fn load(game: &Game, snap: &Value) -> Result<State, String> {
    let unsupported: Vec<&str> = snap["unsupported"].as_array().unwrap().iter().map(|v| v.as_str().unwrap()).collect();
    if !unsupported.is_empty() {
        return Err(unsupported.join("; "));
    }

    // Entidades como em `create_game`: os heróis na ordem do jogo, depois fichas e lacaios
    // na ordem dos números (a ordem em que o Python os criou).
    let mut entities: Vec<Entity> = (0..game.heroes.len()).map(|h| Entity { kind: EntityKind::Hero(h as u8), num: 0 }).collect();
    let mut others: Vec<(u16, EntityKind)> = Vec::new();
    for (ti, (_, _, name)) in TOKEN_SUPPLY.iter().enumerate() {
        for id in snap["tokens"][*name].as_array().unwrap() {
            others.push((num(id.as_str().unwrap()), EntityKind::Token(TOKEN_SUPPLY[ti].0)));
        }
    }
    for (color, list) in snap["minions"].as_object().unwrap() {
        for m in list.as_array().unwrap() {
            let lane = game.board.lanes.iter().position(|l| l.id == m[2].as_str().unwrap()).unwrap() as u8;
            let kind = EntityKind::Minion { team: team(&Value::String(color.clone())), kind: minion_type(&m[1]), lane };
            others.push((num(m[0].as_str().unwrap()), kind));
        }
    }
    others.sort_by_key(|o| o.0);
    entities.extend(others.iter().map(|&(num, kind)| Entity { kind, num }));
    let ids: HashMap<String, EntityId> = entities.iter().enumerate().map(|(i, e)| (game.entity_py_id(e), i as EntityId)).collect();
    assert_eq!(ids.len(), entities.len(), "id de entidade repetido");
    let entity = |v: &Value| -> EntityId { *ids.get(v.as_str().unwrap()).unwrap_or_else(|| panic!("entidade {v}")) };
    let hero = |v: &Value| -> u8 { game.heroes.iter().position(|h| h.id == v.as_str().unwrap()).unwrap_or_else(|| panic!("herói {v}")) as u8 };
    let cards: HashMap<&str, CardId> = game.cards.iter().enumerate().map(|(i, c)| (c.id.as_str(), i as CardId)).collect();
    let card = |v: &Value| -> CardId { *cards.get(v.as_str().unwrap()).unwrap_or_else(|| panic!("carta {v}")) };
    let opt_card = |v: &Value| if v.is_null() { None } else { Some(card(v)) };
    let tile = |v: &Value| game.board.tile_at(Hex { q: int(&v[0]) as i8, r: int(&v[1]) as i8 }).unwrap_or_else(|| panic!("casa {v}"));
    let positions = |v: &Value| {
        let mut pos = vec![None; entities.len()];
        for (id, h) in v.as_object().unwrap() {
            pos[entity(&Value::String(id.clone())) as usize] = Some(tile(h));
        }
        pos
    };

    let mut minions = [Vec::new(), Vec::new()];
    for (color, list) in snap["minions"].as_object().unwrap() {
        minions[team(&Value::String(color.clone())).index()] = list.as_array().unwrap().iter().map(|m| entity(&m[0])).collect();
    }
    let token_pool = TOKEN_SUPPLY.iter().map(|(_, _, name)| snap["tokens"][*name].as_array().unwrap().iter().map(entity).collect()).collect();

    let heroes = game
        .heroes
        .iter()
        .enumerate()
        .map(|(i, gh)| {
            let h = &snap["heroes"][&gh.id];
            let list = |k: &str| h[k].as_array().unwrap().iter().map(card).collect::<Vec<_>>();
            HeroState {
                entity: i as EntityId,
                hand: list("hand"),
                discard: list("discard"),
                played: h["played"].as_array().unwrap().iter().map(opt_card).collect(),
                current: opt_card(&h["current"]),
                gold: int(&h["gold"]) as u8,
                level: int(&h["level"]) as u8,
                items: h["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|p| (serde_json::from_value::<Stat>(p[0].clone()).unwrap(), int(&p[1]) as i8))
                    .collect(),
                resolved_turn_count: int(&h["resolved_turn_count"]) as u8,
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
            }
        })
        .collect();

    let lanes = &game.board.lanes;
    let mut st = State {
        phase: phase(&snap["phase"]),
        round: int(&snap["round"]) as u16,
        turn: int(&snap["turn"]) as u8,
        tie_breaker: team(&snap["tie"]),
        lives: [int(&snap["lives"]["RED"]) as u8, int(&snap["lives"]["BLUE"]) as u8],
        waves: lanes.iter().map(|l| int(&snap["wave"][&l.id]) as u8).collect(),
        battle_zones: lanes.iter().map(|l| game.board.zone_index(snap["bz"][&l.id].as_str().unwrap()).unwrap()).collect(),
        next_entity_id: int(&snap["next_entity_id"]) as u16,
        pos: Vec::new(),
        occupant: vec![None; game.board.tiles.len()],
        heroes,
        cards: card_states,
        minions,
        token_pool,
        last_turn_positions: positions(&snap["last_loc"]),
        stack: Vec::new(),
        ctx: Default::default(),
        request: None,
        pending_inputs: snap["pending_inputs"].as_array().unwrap().iter().map(|p| (hero(&p[0]), opt_card(&p[1]))).collect(),
        unresolved: snap["unresolved"].as_array().unwrap().iter().map(hero).collect(),
        current_actor: snap["current_actor"].as_str().map(|_| entity(&snap["current_actor"])),
        resolution_owner: snap["resolution_owner"].as_str().map(|_| hero(&snap["resolution_owner"])),
        active_effects: Vec::new(),
        probe_depth: 0,
        heroes_defeated_this_round: snap["defeated_this_round"].as_array().unwrap().iter().map(hero).collect(),
        winner: snap["winner"].as_str().map(|_| team(&snap["winner"])),
        entities: Vec::new(),
        pending_upgrades: Vec::new(),
    };
    let pos = positions(&snap["loc"]);
    st.entities = entities;
    st.pos = vec![None; st.entities.len()];
    for (e, p) in pos.iter().enumerate() {
        if let Some(t) = p {
            st.place(e as EntityId, *t);
        }
    }
    Ok(st)
}
