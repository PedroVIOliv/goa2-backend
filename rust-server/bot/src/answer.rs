//! A regra de bolso, parte 2 (B3b): as respostas aos pedidos do motor.
//!
//! Referência: `heuristic_agent.py` (`choose_input`, `score_option`, `_action_score`,
//! `_piece_action_score`, `_basic_attack_score`, `_unit_id_score`, `_hex_score`, `_position_score`,
//! `_defense_score`, `_color_score`, `_clear_score`, `_choose_upgrade` e o que eles chamam). Os
//! ensaios (`_play_out`, `_rehearse_defense`, `_upgrade_trial`) estão em `rehearse.rs`.
//!
//! O Python reconhece o pedido por texto (o prompt "Select tokens to clear.", "Choose which of you
//! performs this action.", "Choose a prepared spell to cast") e a opção pelos metadados (`raw`, `hex`,
//! `type`, `value`, `defense_value`). Aqui o pedido é reconhecido pelo passo que o fez (o topo da
//! pilha: `Step::MultiSelect` com `ClearTargets`, `Step::ChooseActingPiece`, `Step::CastSpell`, um
//! `Step::Select` de número com rótulos) e as opções são `Sel`, com os números do pedido
//! (`Request::option_info`, `Request::context`) lidos onde o Python lê o metadado.
//!
//! O Python guarda, por pedido, as contas que as opções dividem (`_enemies_memo`, `_threats_memo`,
//! `_mover_memo`, `_trials_memo`, `_defense_memo`), chaveadas pela identidade do pedido e do estado.
//! Aqui é uma `Scene` por decisão: nasce com a decisão e some com ela.
//!
//! O sorteio é o do Python, na ordem: o `random()` da exploração e o `choice` (só nos pedidos
//! ensaiados), o `random()` de desempate de cada opção (só nos pedidos de unidade, de número e de
//! cor, depois da nota da opção) e o `choice` do upgrade.

use crate::agent::{Agent, Answer, Ask, Plan};
use crate::style::Style;
use crate::thumb::{Thumb, enemy_tiles, hero_positions, hex, validate_target};
use goa2::data::{Action, Color, Stat};
use goa2::domain::board::{Team, TileId};
use goa2::domain::state::{CardId, EntityId, EntityKind, Game, State};
use goa2::domain::wire::{Meta, V};
use goa2::effects::compute_card_stats;
use goa2::engine::context::Key;
use goa2::engine::end_phase::upgrade_options;
use goa2::engine::steps::Step;
use goa2::engine::steps::selection::TargetType;
use goa2::engine::{Choice, Player, ReqKind, Request, Sel, rules, topology};
use goa2::py::PyRandom;

/// `_OPTION_EXPLORATION`: parte dos pedidos ensaiados respondida ao acaso (só em `choose_input`; o
/// prior da busca fica com o favorito do ensaio).
const OPTION_EXPLORATION: f64 = 0.25;
/// What hitting an ally is worth as a target: never (a rule, not a style).
const ALLY_TARGET: f64 = -5.0;
const POSITIONAL_ACTION_BASELINE: f64 = 3.5;
const POSITIONAL_GAIN_SCALE: f64 = 10.0;
/// `_POSITIONAL_ACTION_CEILING`: logo abaixo da habilidade (`nextafter(4.0, -inf)`).
fn positional_action_ceiling(style: &Style) -> f64 {
    style.prio_skill.next_down()
}

/// Where the enemies are, for the tile score: `tiles[..heroes]` are the heroes, the rest minions;
/// `wave` is the enemy minions that stand in a battle zone where the team has a minion too, each
/// with 1 over the enemy minions left in that zone (only filled when the style asks for it).
pub(crate) struct Foes {
    pub(crate) tiles: Vec<TileId>,
    pub(crate) heroes: usize,
    pub(crate) wave: Vec<(TileId, f64)>,
}

impl Foes {
    pub(crate) fn new(game: &Game, st: &State, team: Team, style: &Style) -> Foes {
        let (tiles, heroes) = enemy_tiles(game, st, team);
        let mut wave = Vec::new();
        if style.wave_position != 0.0 {
            for &at in &tiles[heroes..] {
                if let Some(zone) = game.board.tile(at).zone {
                    let weight = zone_wave_weight(game, st, team, zone);
                    if weight != 0.0 {
                        wave.push((at, weight));
                    }
                }
            }
        }
        Foes {
            tiles,
            heroes,
            wave,
        }
    }
}

/// How much one more enemy minion down is worth in the zone `zone` for the wave: 1 over the enemy
/// minions left there when it is a battle zone and `team` has a minion there too (the last enemy
/// minion down is the push); 0 otherwise.
fn zone_wave_weight(game: &Game, st: &State, team: Team, zone: u8) -> f64 {
    if !st.battle_zones.contains(&zone) {
        return 0.0;
    }
    let count = |t: Team| {
        st.minions[t.index()]
            .iter()
            .filter(|m| st.pos[**m as usize].is_some_and(|p| game.board.tile(p).zone == Some(zone)))
            .count()
    };
    match (count(team), count(team.other())) {
        (0, _) | (_, 0) => 0.0,
        (_, foes) => 1.0 / foes as f64,
    }
}

/// The minions `team` has in the battle zones minus the enemy's: the wave advantage.
pub(crate) fn minion_advantage(game: &Game, st: &State, team: Team) -> i32 {
    let count = |t: Team| {
        st.minions[t.index()]
            .iter()
            .filter(|m| {
                st.pos[**m as usize].is_some_and(|p| {
                    game.board
                        .tile(p)
                        .zone
                        .is_some_and(|z| st.battle_zones.contains(&z))
                })
            })
            .count() as i32
    };
    count(team) - count(team.other())
}

/// Um herói inimigo que ainda age e o ataque que já mostrou: (onde está, até onde alcança).
pub(crate) type Threat = (Vec<TileId>, i32);

/// As contas que as opções de um mesmo pedido dividem.
pub(crate) struct Scene<'a> {
    pub(crate) game: &'a Game,
    pub(crate) st: &'a State,
    pub(crate) req: &'a Request,
    /// `_acting_team`.
    pub(crate) team: Team,
    /// The style of the hero the request is about.
    pub(crate) style: Style,
    /// `_request_enemies`: os do time para o qual foi pedida da última vez.
    enemies: Option<(Team, Foes)>,
    /// `_request_threats`: do herói de que se falou primeiro.
    threats: Option<(u8, Vec<Threat>)>,
    /// `_hex_mover`.
    mover: Option<Option<EntityId>>,
    /// `_option_trials`, na ordem das opções.
    pub(crate) trials: Option<Vec<f64>>,
    /// `_rehearsed_defense`, na ordem das opções (`None`: sem ensaio).
    pub(crate) defense: Option<Vec<Option<bool>>>,
}

impl<'a> Scene<'a> {
    pub(crate) fn new(thumb: &Thumb, game: &'a Game, st: &'a State, req: &'a Request) -> Scene<'a> {
        let team = acting_team(game, st, req);
        // The hero the request is about; a team request with no actor takes the team's first hero.
        let hero = acting_hero(st, req)
            .or_else(|| {
                game.heroes
                    .iter()
                    .position(|g| g.team == team)
                    .map(|h| h as u8)
            })
            .unwrap_or(0);
        Scene {
            game,
            st,
            req,
            team,
            style: *thumb.style_of(hero),
            enemies: None,
            threats: None,
            mover: None,
            trials: None,
            defense: None,
        }
    }

    /// O herói a quem o pedido é dirigido (`state.get_hero(request.player_id)`); um pedido de time
    /// ou simultâneo não tem.
    pub(crate) fn player(&self) -> Option<u8> {
        match self.req.player {
            Player::Hero(h) => Some(h),
            _ => None,
        }
    }

    /// `_request_enemies(state, request, team)`: guarda a conta; `enemies_ref` a lê.
    fn ensure_enemies(&mut self, team: Team) {
        if self.enemies.as_ref().is_none_or(|(t, _)| *t != team) {
            self.enemies = Some((team, Foes::new(self.game, self.st, team, &self.style)));
        }
    }

    fn enemies_ref(&self) -> &Foes {
        static NONE: Foes = Foes {
            tiles: Vec::new(),
            heroes: 0,
            wave: Vec::new(),
        };
        self.enemies.as_ref().map_or(&NONE, |(_, e)| e)
    }

    /// `_request_threats(state, request, hero)`: guarda a conta; `threats_ref` a lê.
    fn ensure_threats(&mut self, hero: u8) {
        if self.threats.as_ref().is_none_or(|(h, _)| *h != hero) {
            self.threats = Some((hero, threats_of(self.game, self.st, hero)));
        }
    }

    fn threats_ref(&self) -> &[Threat] {
        self.threats.as_ref().map_or(&[], |(_, t)| t.as_slice())
    }
}

/// The hero who answers the request or, with none, who acts.
fn acting_hero(st: &State, req: &Request) -> Option<u8> {
    match req.player {
        Player::Hero(h) => Some(h),
        _ => None,
    }
    .or_else(|| st.actor_hero())
}

/// `_acting_team`: o time de quem responde ou, sem herói, de quem age; vermelho por último.
fn acting_team(game: &Game, st: &State, req: &Request) -> Team {
    acting_hero(st, req)
        .map(|h| game.heroes[h as usize].team)
        .unwrap_or(Team::Red)
}

/// O passo que fez o pedido em aberto (o topo da pilha).
pub(crate) fn asking_step(st: &State) -> Option<&Step> {
    st.stack.last().map(|f| &f.step)
}

/// Um "escolha um" com rótulos (o `raw` do Python): o número é só a posição do modo.
fn labelled_number(st: &State) -> bool {
    matches!(
        asking_step(st),
        Some(Step::Select(s))
            if s.target == TargetType::Number && s.number_options.iter().any(|n| !n.1.is_empty())
    )
}

/// `_names_a_color`: "diga uma cor de carta" (as cinco cores do jogo, nenhuma outra).
fn names_a_color(req: &Request) -> bool {
    const FIVE: [Color; 5] = [
        Color::Blue,
        Color::Gold,
        Color::Green,
        Color::Red,
        Color::Silver,
    ];
    req.kind == ReqKind::SelectOption
        && req.options.len() == FIVE.len()
        && FIVE.iter().all(|c| req.options.contains(&Sel::Color(*c)))
}

/// Um número do pedido (o metadado da opção `i`, na chave do Python).
fn option_int(req: &Request, i: usize, key: &str) -> Option<i32> {
    let info = req.option_info.get(i)?;
    info.metadata
        .iter()
        .flatten()
        .find(|(k, _)| *k == key)
        .and_then(|(_, v)| match v {
            V::Int(n) | V::Signed(n) => Some(*n),
            _ => None,
        })
}

/// Uma chave de `request.context` que é um inteiro.
fn context_int(req: &Request, key: &str) -> Option<i32> {
    req.context
        .iter()
        .find(|(k, _)| *k == key)
        .and_then(|(_, m)| match m {
            Meta::V(V::Int(n)) => Some(*n),
            _ => None,
        })
}

/// `_strict_nonnegative_int`.
fn nonnegative(n: Option<i32>) -> Option<i32> {
    n.filter(|n| *n >= 0)
}

/// `max(values, default=default)`.
pub(crate) fn max_or(values: impl IntoIterator<Item = f64>, default: f64) -> f64 {
    values
        .into_iter()
        .fold(None, |best: Option<f64>, v| {
            Some(best.map_or(v, |b| if v > b { v } else { b }))
        })
        .unwrap_or(default)
}

/// `_unit_id_score`: um inimigo vale 10 (mais 2 na zona de batalha), um aliado -5; o que não é
/// de time (ficha) vale 0. Um herói e um lacaio valem o mesmo: qual importa mais (uma morte, ou a
/// contagem de lacaios que decide o empurrão) fica com a busca e o treino. With a `Style` they
/// can differ: `hero_target` and `minion_target` replace the 10, and `wave_target` adds to a
/// minion in a battle zone.
pub(crate) fn unit_id_score(
    game: &Game,
    st: &State,
    unit: EntityId,
    team: Team,
    style: &Style,
) -> f64 {
    let Some(unit_team) = st.team_of(game, unit) else {
        return 0.0;
    };
    if unit_team == team {
        return ALLY_TARGET;
    }
    let positions = entity_positions(game, st, unit);
    let in_battle = positions.iter().any(|&p| {
        game.board
            .tile(p)
            .zone
            .is_some_and(|z| st.battle_zones.contains(&z))
    });
    let minion = matches!(st.entities[unit as usize].kind, EntityKind::Minion { .. });
    let base = if minion {
        style.minion_target
    } else {
        style.hero_target
    };
    let mut score = base + if in_battle { style.battle_bonus } else { 0.0 };
    if minion
        && style.wave_target != 0.0
        && let Some(zone) = positions.first().and_then(|&p| game.board.tile(p).zone)
    {
        score += style.wave_target * zone_wave_weight(game, st, team, zone);
    }
    score
}

/// `state.get_positions(id)`: a casa da entidade; o herói de várias peças, a de cada peça.
fn entity_positions(game: &Game, st: &State, e: EntityId) -> Vec<TileId> {
    match st.entities[e as usize].kind {
        EntityKind::Hero(h) if !game.heroes[h as usize].pieces.is_empty() => {
            hero_positions(game, st, h)
        }
        _ => st.pos[e as usize].into_iter().collect(),
    }
}

/// `_threats`: os heróis inimigos que ainda agem neste turno com um ataque revelado que a mão
/// do herói não bloqueia: (onde estão, até onde o ataque alcança). Só o que é público: as cartas
/// do turno estão viradas para cima depois de reveladas.
pub(crate) fn threats_of(game: &Game, st: &State, hero: u8) -> Vec<Threat> {
    if st.unresolved.is_empty() {
        return Vec::new();
    }
    let team = game.heroes[hero as usize].team;
    let me = st.hero_entity(hero);
    let guard = st.heroes[hero as usize]
        .hand
        .iter()
        .copied()
        .filter(|&c| {
            matches!(
                rules::current_primary(game, st, c),
                Some(Action::Defense | Action::DefenseSkill)
            ) || game.cards[c as usize]
                .secondary_actions
                .iter()
                .any(|(a, _)| *a == Action::Defense)
        })
        .map(|c| {
            let base = rules::base_stat(game, st, c, Stat::Defense);
            rules::computed_stat_card(game, st, me, Stat::Defense, base, Some(c))
        })
        .max()
        .unwrap_or(0);
    let mut out = Vec::new();
    for &h in &st.unresolved {
        if game.heroes[h as usize].team == team {
            continue;
        }
        let Some(card) = st.heroes[h as usize].current else {
            continue;
        };
        if st.cards[card as usize].facedown
            || rules::current_primary(game, st, card) != Some(Action::Attack)
        {
            continue;
        }
        let attack = compute_card_stats(game, st, st.hero_entity(h), card);
        if attack.primary_value > guard {
            out.push((hero_positions(game, st, h), attack.range));
        }
    }
    out
}

impl Thumb {
    /// `_position_score`: quantas zonas a casa está de onde é a luta (a zona de batalha com a
    /// onda) vale 10 por zona; dentro da zona, aproximar-se do inimigo mais perto (até 1 ponto);
    /// e o preço de terminar onde um inimigo que ainda age acerta. `None`: a casa não é de zona
    /// nenhuma. The approach is the bigger of the nearest hero's and the nearest minion's pull, each
    /// with its own weight (the nearest enemy of all when the weights are equal, as it always was);
    /// `wave_position` adds the pull of the minions in the battle zones.
    pub(crate) fn position_score(
        &self,
        game: &Game,
        st: &State,
        destination: TileId,
        foes: &Foes,
        threats: &[Threat],
        style: &Style,
    ) -> Option<f64> {
        let zone = game.board.tile(destination).zone?;
        let from_fight = self.zones.fight_distance(st, zone);
        let zones = game.board.zones.len();
        let at = hex(game, destination);
        let closeness = |tile: TileId| {
            let d = topology::distance(game, st, at, hex(game, tile), &[]);
            f64::max(0.0, 1.0 - f64::from(d) / 10.0)
        };
        let mut approach = 0.0;
        for (weight, tiles) in [
            (style.approach_hero, &foes.tiles[..foes.heroes]),
            (style.approach_minion, &foes.tiles[foes.heroes..]),
        ] {
            // The nearest of a kind pulls the most.
            let pull = tiles
                .iter()
                .map(|&e| closeness(e))
                .fold(None::<f64>, |best, c| Some(best.map_or(c, |b| b.max(c))));
            if let Some(pull) = pull {
                approach = f64::max(approach, weight * pull);
            }
        }
        let wave = foes
            .wave
            .iter()
            .map(|&(tile, share)| style.wave_position * share * closeness(tile))
            .fold(0.0, f64::max);
        let exposed = threats
            .iter()
            .filter(|(positions, reach)| {
                positions
                    .iter()
                    .any(|&p| topology::distance(game, st, hex(game, p), at, &[]) <= *reach)
            })
            .count();
        let mut score = style.zone_step * (zones - from_fight) as f64 + approach;
        if wave != 0.0 {
            score += wave;
        }
        Some(score - style.exposure * exposed as f64)
    }

    /// `_tried`: as escolhas cujas opções não dizem nada sozinhas (um modo de "escolha um" com
    /// rótulos, cujo número é só a posição; qual feitiço lançar; qual peça faz a ação), ensaiadas.
    pub(crate) fn tried(&self, sc: &Scene<'_>) -> bool {
        if !self.config.try_options || sc.req.options.len() < 2 {
            return false;
        }
        match sc.req.kind {
            ReqKind::SelectNumber => labelled_number(sc.st),
            ReqKind::SelectUnit => piece_prompt(sc.st),
            ReqKind::SelectCard => matches!(asking_step(sc.st), Some(Step::CastSpell(_))),
            _ => false,
        }
    }

    /// `choose_input`, com `scores` guardando a nota de cada opção (`None` onde a decisão não a
    /// calculou: a exploração ao acaso, o upgrade, o pedido sem opções), na ordem das opções. A
    /// conferência compara as notas, não só a resposta.
    pub(crate) fn choose_input(
        &mut self,
        rng: &mut PyRandom,
        game: &Game,
        st: &State,
        req: &Request,
        mut scores: Option<&mut Vec<Option<f64>>>,
    ) -> Option<Answer> {
        let n = req.options.len();
        if let Some(out) = scores.as_mut() {
            out.clear();
            // O pedido de upgrade do Python não tem opções (as ofertas vão no contexto): nada a
            // pontuar. O do motor lista as cartas de todos os pares.
            if req.kind != ReqKind::UpgradePhase {
                out.resize(n, None);
            }
        }
        if req.kind == ReqKind::UpgradePhase {
            return self.choose_upgrade(rng, game, st, None);
        }
        if n == 0 {
            return req.can_skip.then_some(Answer::Skip);
        }
        let mut sc = Scene::new(self, game, st, req);
        if self.tried(&sc) && !piece_prompt(st) && rng.random() < OPTION_EXPLORATION {
            // Fica com os outros modos nas partidas de onde as redes aprendem: o que um modo
            // prepara (uma torre, uma ficha) só aparece depois (05/12).
            self.covered(|c| c.hit("answer:exploration"));
            return Some(Answer::Sel(rng.choice(&req.options)));
        }
        // Alvos iguais (um herói e um lacaio valem o mesmo), modos de "escolha um" e cores
        // nomeadas desempatam ao acaso, não pela ordem da lista (a primeira cor, AZUL, foi dita
        // 270 vezes em 270, 06/12).
        let tie_break = matches!(
            req.kind,
            ReqKind::SelectUnit | ReqKind::SelectUnitOrToken | ReqKind::SelectNumber
        ) || names_a_color(req);
        let mut best: Option<(usize, f64, f64)> = None;
        for i in 0..n {
            let score = self.score_option(&mut sc, i);
            if let Some(out) = scores.as_mut() {
                out[i].get_or_insert(score);
            }
            let tie = if tie_break { rng.random() } else { 0.0 };
            if best.is_none_or(|(_, s, t)| (score, tie) > (s, t)) {
                best = Some((i, score, tie));
            }
        }
        let (best, score, _) = best?;
        if req.can_skip && score < 0.0 {
            // Toda opção machuca (uma ficha aliada a limpar): não pegar nenhuma é melhor. A Tali
            // limpou o Pyro do Widget, partida 4aa7a270ccab (05/12).
            self.covered(|c| c.hit(format!("answer:{}:skip_all_hurt", req.kind.name())));
            return Some(Answer::Skip);
        }
        self.covered(|c| c.hit(format!("answer:{}", req.kind.name())));
        Some(Answer::Sel(req.options[best]))
    }

    /// `score_option`: a nota estática da opção `i` (maior é melhor). Pura, a não ser pelos
    /// ensaios, que só leem o jogo.
    pub(crate) fn score_option(&mut self, sc: &mut Scene<'_>, i: usize) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let option = req.options[i];
        match req.kind {
            ReqKind::ChooseAction => self.action_score(sc, i),
            ReqKind::SelectUnit | ReqKind::SelectUnitOrToken => {
                let team = sc.team;
                if matches!(asking_step(st), Some(Step::MultiSelect(m)) if m.output_key == Key::ClearTargets)
                {
                    self.covered(|c| c.hit("answer:unit:clear_targets"));
                    return clear_score(game, st, option, team);
                }
                if self.tried(sc) {
                    self.covered(|c| c.hit(format!("answer:tried:{}", req.kind.name())));
                    return self.option_trials(sc, i);
                }
                let entity = |o: &Sel| match o {
                    Sel::Entity(e) => Some(*e),
                    _ => None,
                };
                if req
                    .options
                    .iter()
                    .all(|o| entity(o).is_some_and(|e| st.team_of(game, e) == Some(team)))
                {
                    // Só aliados na mesa (quem pode pegar uma carta de volta, com quem trocar):
                    // ajudar vale mais que pular, que o -5 abaixo fazia ganhar (Tali, Snorri,
                    // varredura de 05/12).
                    self.covered(|c| c.hit("answer:unit:allies_only"));
                    return 1.0;
                }
                let score =
                    entity(&option).map_or(0.0, |e| unit_id_score(game, st, e, team, &sc.style));
                if score == 0.0
                    && let Some(e) = entity(&option)
                    && !st.entities[e as usize].kind.is_unit()
                    && let Some(hero) = sc.player()
                    && self.pick_closes_the_text(game, st, hero, e)
                {
                    // Uma ficha (sem time, então 0) que não deixa nada ao resto da carta: o
                    // Phantasmal Warrior tirava uma Ilusão que não alcança herói nenhum e não
                    // atacava ninguém em 54 de 114 jogadas (06/12).
                    self.covered(|c| c.hit("answer:unit:token_closes_text"));
                    return -0.5;
                }
                score
            }
            ReqKind::SelectHex | ReqKind::ChooseRespawnHex => self.hex_option_score(sc, option),
            _ => {
                if self.tried(sc) {
                    self.covered(|c| c.hit(format!("answer:tried:{}", req.kind.name())));
                    return self.option_trials(sc, i);
                }
                if names_a_color(req) {
                    self.covered(|c| c.hit("answer:color"));
                    return match option {
                        Sel::Color(c) => color_score(game, st, sc.team, c),
                        _ => 0.0,
                    };
                }
                match req.kind {
                    ReqKind::SelectNumber => match option {
                        // Um modo rotulado que não foi ensaiado: o número é só a posição, nenhum
                        // modo é preferido (o desempate é ao acaso). Uma quantidade (empurrar,
                        // andar, repetir): mais costuma ser melhor.
                        Sel::Int(_) if labelled_number(st) => 0.0,
                        Sel::Int(n) => n as f64,
                        _ => 0.0,
                    },
                    ReqKind::SelectCardOrPass => self.defense_score(sc, i),
                    ReqKind::SelectCard => match (option, sc.player()) {
                        // Uma carta de volta do descarte (pega, ou executada): sem nota, pular
                        // empatava com ela (Tali, Misa, Brogan, Wuk, Ursafar, Garrus, varredura
                        // de 05/12).
                        (Sel::Card(c), Some(h)) if st.heroes[h as usize].discard.contains(&c) => {
                            self.covered(|cov| cov.hit("answer:card:from_discard"));
                            1.0
                        }
                        _ => 0.0,
                    },
                    // Voltar ao tabuleiro vale mais que esperar um turno fora dele.
                    ReqKind::ChooseRespawn => f64::from(option == Sel::Choice(Choice::Respawn)),
                    // A parte opcional da carta que o herói escolheu jogar (uma passiva, a risada
                    // da NebKher): dizer não a desperdiça. Sem nota, a busca desempatava no ruído
                    // e a NebKher jogava a Diabolical Laughter sem rir (partida 8ea6a1597695,
                    // 05/12).
                    ReqKind::ConfirmPassive => f64::from(option == Sel::Choice(Choice::Yes)),
                    // Sem preferência entre opções concretas.
                    _ => 0.0,
                }
            }
        }
    }

    /// `_hex_mover` e o resto do ramo de casas de `score_option`.
    fn hex_option_score(&mut self, sc: &mut Scene<'_>, option: Sel) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let team = sc.team;
        let mover = *sc.mover.get_or_insert_with(|| hex_mover(game, st));
        let mover_hero = mover.and_then(|m| st.hero_of(m));
        let own = mover_hero.is_some() && mover_hero == sc.player();
        if req.can_skip
            && own
            && st
                .current_actor
                .and_then(|a| st.team_of(game, a))
                .is_some_and(|t| t != team)
        {
            // Um movimento que a carta de um inimigo te oferece: é para ele (o Throw the Gauntlet
            // da Rowenna paga 2 moedas a ela); os bots sempre aceitavam, ~7 moedas por jogo dela
            // (varredura de 05/12).
            self.covered(|c| c.hit("answer:hex:foreign_move"));
            return -1.0;
        }
        let Sel::Hex(at) = option else {
            return 0.0;
        };
        let Some(tile) = game.board.tile_at(at) else {
            return 0.0;
        };
        sc.ensure_enemies(team);
        let threats: &[Threat] = match mover_hero {
            Some(hero) if own => {
                sc.ensure_threats(hero);
                sc.threats_ref()
            }
            _ => &[],
        };
        self.position_score(game, st, tile, sc.enemies_ref(), threats, &sc.style)
            .unwrap_or(0.0)
    }

    /// `_defense_score`: não bloquear (passar, ou uma carta abaixo do ataque) é derrota, então
    /// bloqueia com a carta que cobre o ataque com a menor sobra e guarda as mais fortes. Uma carta
    /// que não bloqueia é pior que passar: o herói cai do mesmo jeito e a carta se vai. Guardar
    /// uma carta para um turno depois (viagem rápida, um segundo atacante, o renascimento) fica
    /// com a busca.
    fn defense_score(&mut self, sc: &mut Scene<'_>, i: usize) -> f64 {
        let req = sc.req;
        if req.options[i] == Sel::Choice(Choice::Pass) {
            return 0.0;
        }
        let value = option_int(req, i, "defense_value").unwrap_or(0);
        let needed = context_int(req, "defense_needed");
        let blocks = self.rehearsed_defense(sc, i);
        if let Some(blocks) = blocks {
            // Uma defesa com texto (o Dodge do Tigerclaw bloqueia ataque à distância, o Crowd
            // Control da Razzle dá +2 a uma peça perto): o número impresso diz pouco, então foi
            // jogada numa cópia. Lida pelo número, o Tigerclaw passava e morria com o bloqueio
            // na mão em 48 de 190 mortes, a Razzle em 73 de 224 (varredura de 05/12).
            self.covered(|c| c.hit(format!("answer:defense:rehearsed:{blocks}")));
            if !blocks {
                return -1.0;
            }
            let spare = match needed {
                Some(needed) if value >= needed => value - needed,
                _ => 0,
            };
            return 10.0 - 0.5 * f64::from(spare);
        }
        let Some(needed) = needed else {
            return f64::from(value);
        };
        if value < needed {
            return -1.0;
        }
        10.0 - 0.5 * f64::from(value - needed)
    }

    // --- o menu de ação ---------------------------------------------------------------------

    /// `_action_score`.
    fn action_score(&mut self, sc: &mut Scene<'_>, i: usize) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let Sel::Action(action) = req.options[i] else {
            return 0.0;
        };
        let fallback = sc.style.action_priority(action);
        let actor = st
            .current_actor
            .or_else(|| sc.player().map(|h| st.hero_entity(h)));
        if action == Action::Skill && self.config.live_hints && st.round == 1 {
            let card = actor
                .and_then(|a| st.hero_of(a))
                .and_then(|h| st.heroes[h as usize].current);
            if card.is_some_and(|c| crate::thumb::is_live_opening_card(&game.cards[c as usize].id))
            {
                self.covered(|c| c.hit("answer:action:live_opening"));
                return fallback + sc.style.live_opening;
            }
        }
        if action == Action::Clear {
            let team = sc.team;
            self.covered(|c| c.hit("answer:action:clear"));
            return match actor {
                Some(a) if enemy_token_in_reach(game, st, a, team) => fallback,
                _ => -1.0,
            };
        }
        if !matches!(
            action,
            Action::Movement | Action::FastTravel | Action::Attack
        ) {
            return fallback;
        }
        let Some(actor) = actor else {
            return fallback;
        };
        let board_actor = st.board_actor(actor);
        let Some(hero) = st.hero_of(actor) else {
            return fallback;
        };
        if st.heroes[hero as usize].current.is_none() {
            return fallback;
        }
        // O herói de várias peças (a Razzle) escolhe a peça depois da ação: ela vale o que a
        // melhor peça faz dela. Pontuada pela prioridade plana, qualquer habilidade vencia sair
        // da base (05/12).
        let mut pieces = vec![board_actor];
        if !game.heroes[hero as usize].pieces.is_empty() && board_actor == actor {
            pieces = st.piece_ids(game, hero);
        }
        max_or(
            pieces
                .into_iter()
                .map(|piece| self.piece_action_score(sc, i, action, hero, piece)),
            fallback,
        )
    }

    /// `_piece_action_score`.
    fn piece_action_score(
        &mut self,
        sc: &mut Scene<'_>,
        i: usize,
        action: Action,
        hero: u8,
        piece: EntityId,
    ) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let style = sc.style;
        let fallback = style.action_priority(action);
        let Some(current) = st.position(piece) else {
            return fallback;
        };
        if !st.entities[piece as usize].kind.is_unit() {
            return fallback;
        }
        if action == Action::Attack {
            return self.basic_attack_score(sc, i, hero, piece, fallback);
        }
        let Some(team) = st.team_of(game, piece) else {
            return fallback;
        };
        sc.ensure_threats(hero);
        sc.ensure_enemies(team);
        let Some(current_score) = self.position_score(
            game,
            st,
            current,
            sc.enemies_ref(),
            sc.threats_ref(),
            &style,
        ) else {
            return fallback;
        };
        let destinations: Vec<TileId> = if action == Action::Movement {
            let Some(movement) = nonnegative(option_int(req, i, "value")) else {
                return fallback;
            };
            if st.current_actor == Some(piece) {
                rules::find_reachable(game, st, current, movement, false, None)
            } else {
                let mut mover = st.clone();
                mover.current_actor = Some(piece);
                rules::find_reachable(game, &mover, current, movement, false, None)
            }
        } else {
            fast_travel_destinations(game, st, piece)
        };
        let legal: Vec<f64> = destinations
            .iter()
            .filter_map(|&d| {
                self.position_score(game, st, d, sc.enemies_ref(), sc.threats_ref(), &style)
            })
            .collect();
        if legal.is_empty() {
            return fallback;
        }
        let gain = max_or(legal, f64::NEG_INFINITY) - current_score;
        let positional = POSITIONAL_ACTION_BASELINE + gain / POSITIONAL_GAIN_SCALE;
        let positions = hero_positions(game, st, hero);
        let mut score =
            if self.config.live_hints && gain > 0.0 && !self.engaged(game, st, hero, &positions) {
                // Longe da luta, um movimento que aproxima o herói (do trono inimigo ou do inimigo
                // mais perto) vale mais que uma habilidade.
                style.prio_skill + gain / POSITIONAL_GAIN_SCALE
            } else {
                positional.min(positional_action_ceiling(&style))
            };
        if action == Action::Movement
            && self.config.live_hints
            && self.fast_travel_beats_walking(sc, hero, current, &destinations)
        {
            score -= style.live_fast_travel;
        }
        score
    }

    /// `_fast_travel_beats_walking`: a viagem rápida costuma ganhar de andar (Jonathan,
    /// 29/11/2026), a não ser que andar chegue a outra zona com unidades inimigas ou que o
    /// movimento da carta faça algo próprio.
    fn fast_travel_beats_walking(
        &self,
        sc: &Scene<'_>,
        hero: u8,
        current: TileId,
        destinations: &[TileId],
    ) -> bool {
        let enemies = &sc.enemies_ref().tiles;
        let (game, st) = (sc.game, sc.st);
        if !sc.req.options.contains(&Sel::Action(Action::FastTravel)) {
            return false;
        }
        let Some(card) = st.heroes[hero as usize].current else {
            return false;
        };
        if rules::current_primary(game, st, card) == Some(Action::Movement)
            && !game.cards[card as usize].effect_id.is_empty()
        {
            return false;
        }
        let here = game.board.tile(current).zone;
        let zone_of = |t: TileId| game.board.tile(t).zone;
        let enemy_zones: Vec<u8> = enemies
            .iter()
            .filter_map(|&e| zone_of(e))
            .filter(|z| Some(*z) != here)
            .collect();
        !destinations
            .iter()
            .any(|&d| zone_of(d).is_some_and(|z| enemy_zones.contains(&z)))
    }

    /// `_basic_attack_score`.
    fn basic_attack_score(
        &mut self,
        sc: &Scene<'_>,
        i: usize,
        hero: u8,
        source: EntityId,
        fallback: f64,
    ) -> f64 {
        let (game, st, req) = (sc.game, sc.st, sc.req);
        let Some(card) = st.heroes[hero as usize].current else {
            return fallback;
        };
        let Some(attack_value) = nonnegative(option_int(req, i, "value")) else {
            return fallback;
        };
        let def = &game.cards[card as usize];
        let is_primary_attack = rules::current_primary(game, st, card) == Some(Action::Attack);
        let has_card_text = is_primary_attack && !def.effect_id.is_empty();
        if !is_primary_attack
            && !def
                .secondary_actions
                .iter()
                .any(|(a, _)| *a == Action::Attack)
        {
            return fallback;
        }
        let Some(source_team) = st.team_of(game, source) else {
            return fallback;
        };
        let range = compute_card_stats(game, st, st.hero_entity(hero), card).range;
        let mut best: Option<f64> = None;
        for (h, g) in game.heroes.iter().enumerate() {
            if g.team == source_team {
                continue;
            }
            let pieces = st.piece_ids(game, h as u8);
            let targets = if pieces.is_empty() {
                vec![st.hero_entity(h as u8)]
            } else {
                pieces
            };
            for target in targets {
                if validate_target(game, st, source, target, range) {
                    let s = unit_id_score(game, st, target, source_team, &sc.style);
                    best = Some(best.map_or(s, |b| b.max(s)));
                }
            }
        }
        for &target in st.minions[source_team.other().index()].iter() {
            if validate_target(game, st, source, target, range) {
                let s = unit_id_score(game, st, target, source_team, &sc.style);
                best = Some(best.map_or(s, |b| b.max(s)));
            }
        }
        let Some(best) = best else {
            // Nada a acertar daqui: o ataque acabaria o turno como um segurar, a não ser que o
            // texto ande antes (Combat Reflexes: "Antes do ataque: você pode se mover 1 casa"),
            // lido como o planejamento o lê. Sem isto a carta planejada como ataque andava, 75
            // de 209 jogadas.
            if has_card_text && self.text_open(game, st, hero, card, None) == Some(true) {
                self.covered(|c| c.hit("answer:attack:nothing_to_hit_text_open"));
                return fallback;
            }
            self.covered(|c| c.hit("answer:attack:nothing_to_hit"));
            return sc.style.action_priority(Action::Hold);
        };
        if has_card_text {
            self.covered(|c| c.hit("answer:attack:card_text"));
            return fallback;
        }
        self.covered(|c| c.hit("answer:attack:plain"));
        fallback + f64::from(attack_value) / 10.0 + best / 10.0
    }

    // --- o upgrade ---------------------------------------------------------------------------

    /// `_choose_upgrade`: qual cor melhorar e qual carta do par levar (a outra vira item). Antes
    /// era sempre a primeira carta da cor de ataque, e metade das cartas de nível II e III nunca
    /// era jogada: a Misa ficava com uma carta de ataque 3 (28,5% das partidas dela ganhas; 49,5%
    /// com a mais forte), o Arien e a Ursafar com itens que os carregavam (varredura de 05/12).
    /// Com `try_upgrades`, cada opção joga a próxima rodada numa cópia e vence a que sai à frente
    /// em vidas (escolha do Jonathan, 05/12); senão, e no empate, sorteia entre as opções.
    ///
    /// `only`: os heróis que o agente pode melhorar. O servidor entrega ao bot o pedido filtrado
    /// para os heróis de bot (`_filter_upgrade_request_to_bots`: um humano que ainda deve o dele
    /// nunca é escolhido); a simulação e o gerador deixam `None` (todos são do agente).
    fn choose_upgrade(
        &mut self,
        rng: &mut PyRandom,
        game: &Game,
        st: &State,
        only: Option<&[u8]>,
    ) -> Option<Answer> {
        for &(hero, remaining) in &st.pending_upgrades {
            if remaining == 0 || only.is_some_and(|only| !only.contains(&hero)) {
                continue;
            }
            let mut choices: Vec<CardId> = upgrade_options(game, st, hero)
                .into_iter()
                .flatten()
                .collect();
            if choices.is_empty() {
                continue;
            }
            self.upgrade_scores = None;
            if self.config.try_upgrades && choices.len() > 1 {
                let scores: Vec<(CardId, f64)> = choices
                    .iter()
                    .map(|&c| (c, self.upgrade_trial(game, st, hero, c)))
                    .collect();
                let best = max_or(scores.iter().map(|s| s.1), f64::NEG_INFINITY);
                choices.retain(|c| scores.iter().any(|(x, s)| x == c && *s == best));
                self.upgrade_scores = Some((hero, scores));
                self.covered(|c| c.hit("answer:upgrade:trial"));
            } else {
                self.covered(|c| c.hit("answer:upgrade:drawn"));
            }
            return Some(Answer::Upgrade {
                hero,
                card: rng.choice(&choices),
            });
        }
        None
    }

    /// As notas do último upgrade ensaiado (as vidas à frente de cada carta oferecida), para a
    /// conferência; `None` depois de um sorteado.
    pub fn upgrade_scores(&self) -> Option<&(u8, Vec<(CardId, f64)>)> {
        self.upgrade_scores.as_ref()
    }

    /// `choose_input` do agente de um time só (`Thumb::for_team`): a resposta ao pedido em aberto
    /// de quem for, sorteando do gerador do time. É o que a busca chama para o ambiente (os
    /// outros heróis e o `UPGRADE_PHASE` dentro de uma simulação) e para a continuação. `None`:
    /// o pedido não tem resposta (ou o estado está sem os números do pedido).
    pub(crate) fn respond(&mut self, game: &Game, st: &State, req: &Request) -> Option<Answer> {
        if !st.numbers() {
            return None;
        }
        self.with_rng(0, |this, rng| this.choose_input(rng, game, st, req, None))
    }

    /// `HeuristicPrior.score` num pedido: a nota estática de cada opção, na ordem das opções, sem
    /// sortear nada (os ensaios só leem o jogo). `out` é limpo antes.
    pub(crate) fn score_options(
        &mut self,
        game: &Game,
        st: &State,
        req: &Request,
        out: &mut Vec<f64>,
    ) {
        out.clear();
        let mut sc = Scene::new(self, game, st, req);
        for i in 0..req.options.len() {
            out.push(self.score_option(&mut sc, i));
        }
    }

    /// A resposta ao pedido em aberto, com a nota de cada opção em `scores` (a conferência).
    pub fn answer_scored(
        &mut self,
        game: &Game,
        st: &State,
        ask: &Ask<'_>,
        scores: Option<&mut Vec<Option<f64>>>,
    ) -> Option<Answer> {
        if !st.numbers() {
            // Sem os números do pedido a regra de bolso não tem como pontuar: o condutor liga
            // (`Agent::wants_numbers`).
            return None;
        }
        if ask.request.kind == ReqKind::UpgradePhase {
            // O pedido de upgrade é visto só pelos heróis de `ask.owned` (os de bot, no servidor).
            if let Some(out) = scores {
                out.clear();
            }
            return self.with_rng(ask.owner, |this, rng| {
                this.choose_upgrade(rng, game, st, Some(ask.owned))
            });
        }
        self.with_rng(ask.owner, |this, rng| {
            this.choose_input(rng, game, st, ask.request, scores)
        })
    }
}

impl Agent for Thumb {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.choose_planning(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.answer_scored(game, st, ask, None)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// `request.prompt == _PIECE_PROMPT`: qual peça do herói de várias peças faz a ação.
fn piece_prompt(st: &State) -> bool {
    matches!(asking_step(st), Some(Step::ChooseActingPiece { .. }))
}

/// `_color_score`: os heróis inimigos que ainda podem ter uma carta da cor: nenhuma das deles
/// mostra a cor virada para cima entre as cartas do turno, as da rodada e o descarte, que todos
/// veem.
fn color_score(game: &Game, st: &State, team: Team, color: Color) -> f64 {
    let mut score = 0.0;
    for (h, g) in game.heroes.iter().enumerate() {
        if g.team == team {
            continue;
        }
        let hs = &st.heroes[h];
        let shown = hs
            .current
            .into_iter()
            .chain(hs.played.iter().flatten().copied())
            .chain(hs.discard.iter().copied());
        let gone = shown
            .filter(|&c| !st.cards[c as usize].facedown)
            .any(|c| game.cards[c as usize].color == Some(color));
        score += f64::from(u8::from(!gone));
    }
    score
}

/// `_token_team`: o time do herói que pôs a ficha.
fn token_team(game: &Game, st: &State, token: EntityId) -> Option<Team> {
    if !matches!(st.entities[token as usize].kind, EntityKind::Token(_)) {
        return None;
    }
    st.entities[token as usize]
        .owner
        .map(|h| game.heroes[h as usize].team)
}

/// `_clear_score`: limpar a ficha de um inimigo ajuda; a de um aliado (o Pyro do Widget) machuca.
fn clear_score(game: &Game, st: &State, option: Sel, team: Team) -> f64 {
    let Sel::Entity(e) = option else {
        return 0.0;
    };
    match token_team(game, st, e) {
        None => 0.0,
        Some(owner) if owner == team => -5.0,
        Some(_) => 5.0,
    }
}

/// `_enemy_token_in_reach`: uma ficha de um inimigo que a ação de limpar alcança: ao lado do
/// herói.
fn enemy_token_in_reach(game: &Game, st: &State, actor: EntityId, team: Team) -> bool {
    let positions = entity_positions(game, st, actor);
    st.token_pool
        .iter()
        .flatten()
        .copied()
        .filter_map(|t| st.pos[t as usize].map(|at| (t, at)))
        .filter(|&(t, _)| token_team(game, st, t).is_some_and(|owner| owner != team))
        .any(|(_, at)| {
            positions
                .iter()
                .any(|&p| topology::distance(game, st, hex(game, p), hex(game, at), &[]) <= 1)
        })
}

/// `FastTravelDestinationFilter(unit_id=...).destinations(...)`: as casas que a viagem rápida de
/// `unit` aceita, de onde ela estiver.
fn fast_travel_destinations(game: &Game, st: &State, unit: EntityId) -> Vec<TileId> {
    use goa2::engine::filters::{Cand, Filter};
    let bound = Filter::FastTravelDestination {
        unit: Some(unit),
        require_zone_change: false,
    }
    .bind(game, st);
    let Some(tiles) = bound.tiles(game) else {
        return Vec::new();
    };
    let mut tiles = tiles.into_owned();
    tiles.sort_unstable();
    tiles.retain(|&t| bound.check(game, st, Cand::Tile(t)));
    tiles
}

/// `_hero_card(hero, id) is not None`: a carta é do herói, resolvida, descartada ou na mão.
pub(crate) fn hero_has_card(st: &State, hero: u8, card: CardId) -> bool {
    let hs = &st.heroes[hero as usize];
    hs.played
        .iter()
        .flatten()
        .chain(&hs.discard)
        .chain(&hs.hand)
        .any(|&c| c == card)
}

/// `_hex_mover`: a unidade que uma escolha de casa em aberto move ou põe: o passo de mover ou
/// pôr, debaixo da escolha na pilha, que lê a resposta dela (um movimento ou uma viagem rápida:
/// a peça que age). `None` quando a escolha não move ninguém (uma ficha, as minas da Min).
fn hex_mover(game: &Game, st: &State) -> Option<EntityId> {
    let top = st.stack.last()?;
    if let Step::SpawnHeroPiece(p) = &top.step {
        return Some(st.hero_entity(p.hero));
    }
    let key = match &top.step {
        Step::Select(s) => s.output_key,
        Step::MultiSelect(m) => m.output_key,
        _ => return None,
    };
    let _ = game;
    for frame in st.stack.iter().rev().skip(1) {
        let unit = match &frame.step {
            Step::MoveUnit(m) if m.destination_key == key => m.unit.resolve(st),
            Step::PlaceUnit {
                unit,
                destination_key,
                ..
            } if *destination_key == key => unit.resolve(st),
            Step::FastTravelUnit {
                unit,
                destination_key,
                ..
            } if *destination_key == key => Some(*unit),
            Step::MinePathChoice {
                destination_key,
                unit,
                ..
            } if *destination_key == key => Some(*unit),
            Step::MoveSequence(m) if m.destination_key == key => Some(st.hero_entity(m.unit)),
            // Move uma ficha, não uma unidade.
            Step::MoveToken(m) if m.destination_key == key => return None,
            _ => continue,
        };
        return unit.or(st.current_actor);
    }
    None
}
