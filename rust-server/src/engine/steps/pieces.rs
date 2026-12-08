//! Passos do herói de várias peças (a Razzle): escolher a peça que age, ligar uma peça, pôr peças
//! da reserva no tabuleiro, tirá-las e o empurrão espelhado. Referência: `goa2/engine/steps/
//! pieces.py`.
//!
//! Só a Razzle usa. Nenhum destes passos entra no caminho dos outros 31 heróis: o herói de uma
//! peça sai de `choose_acting_piece` na primeira linha.

use crate::domain::board::{Hex, TileId};
use crate::domain::state::{EntityId, Game, State};
use crate::domain::wire::{EventType, GameEvent, Meta, Prompt, V};
use crate::engine::active::{self, DisplacementType};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Cand, Filter};
use crate::engine::steps::Step;
use crate::engine::{Base, Choice, Frame, Player, ReqKind, Request, Sel, StepResult, topology};
use crate::engine::{rules, steps::movement::MoveUnit};

/// O que `RemoveHeroPieceStep` faz (`mode`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum RemoveMode {
    /// Tira uma peça à escolha (`"choose_one"`).
    ChooseOne,
    /// Tira todas menos a que age, sem perguntar (`"all_others"`).
    AllOthers,
    /// Tira peças à escolha, uma a uma, até sobrar `min_remaining` (`"choose_any"`).
    ChooseAny,
}

/// `RemoveHeroPieceStep(hero_id, mode, min_remaining)`.
#[derive(Copy, Clone, Debug)]
pub struct RemoveHeroPiece {
    pub hero: u8,
    pub mode: RemoveMode,
    pub min_remaining: u8,
}

/// `ChooseActingPieceStep`: liga a peça que faz a ação (`acting_piece_id`). Só as peças que podem
/// fazer a ação em curso entram na escolha (uma peça dentro de uma zona proibida não pode), e
/// com uma só ela é ligada sem perguntar.
pub fn choose_acting_piece(hero: u8, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    // Os outros 31 heróis: nenhuma peça a escolher.
    if game.heroes[hero as usize].pieces.is_empty() {
        return StepResult::done();
    }
    choose_acting_piece_slow(hero, base, game, st)
}

#[inline(never)]
fn choose_acting_piece_slow(hero: u8, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
    let mut pieces = st.piece_ids(game, hero);
    if pieces.is_empty() {
        return StepResult::done();
    }
    if let Some(Val::Action(act)) = st.ctx.some(Key::CurrentActionType) {
        let card = st.heroes[hero as usize].current;
        let legal: Vec<EntityId> = pieces
            .iter()
            .copied()
            .filter(|&p| rules::can_perform_action(game, st, p, *act, card))
            .collect();
        if !legal.is_empty() {
            pieces = legal;
        }
    }
    if let [only] = pieces[..] {
        st.acting_piece = Some(only);
        return StepResult::done();
    }
    if let Some(Sel::Entity(p)) = base.pending.take()
        && pieces.contains(&p)
    {
        st.acting_piece = Some(p);
        return StepResult::done();
    }
    // "{nome} at ({q}, {r}, {s})": o texto de cada opção não vai no fio (`SELECT_UNIT`).
    let options = pieces.into_iter().map(Sel::Entity).collect();
    st.ask(Request::new(
        ReqKind::SelectUnit,
        Player::Hero(hero),
        Prompt::new("Choose which of you performs this action."),
        options,
    ))
}

/// `SetActingPieceStep(hero_id, piece_key=...)`: liga a peça guardada no contexto. Sem peça, ou
/// uma que não é peça no tabuleiro do herói, nada acontece (obrigatório: aborta a ação).
pub fn set_acting_piece(
    hero: u8,
    piece_key: Key,
    base: &Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(piece) = st.ctx.entity(piece_key) else {
        return StepResult::done();
    };
    if !st.piece_ids(game, hero).contains(&piece) {
        return StepResult::abort_if(!base.optional);
    }
    st.acting_piece = Some(piece);
    StepResult::done()
}

/// `SpawnHeroPieceStep(hero_id, max_count, radius)`: até `max_count` peças da reserva vão para
/// casas vazias no raio da peça que age, uma pergunta de cada vez (pode pular).
#[derive(Copy, Clone, Debug)]
pub struct SpawnHeroPiece {
    pub hero: u8,
    pub max_count: u8,
    pub radius: u8,
}

impl SpawnHeroPiece {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let pieces = &game.heroes[self.hero as usize].pieces;
        if pieces.is_empty() || self.max_count == 0 {
            return StepResult::done();
        }
        let Some(&new_piece) = pieces.iter().find(|&&p| st.pos[p as usize].is_none()) else {
            return StepResult::done();
        };
        let supply = pieces
            .iter()
            .filter(|&&p| st.pos[p as usize].is_none())
            .count();
        let valid = self.valid_hexes(game, st);
        if valid.is_empty() {
            return StepResult::done();
        }
        match base.pending.take() {
            Some(Sel::Choice(Choice::Skip)) => return StepResult::done(),
            Some(Sel::Hex(target)) if valid.contains(&target) => {
                let tile = game
                    .board
                    .tile_at(target)
                    .expect("casa válida está no tabuleiro");
                st.place(new_piece, tile);
                let hero_entity = st.hero_entity(self.hero);
                let hero = self.hero;
                st.emit(|| {
                    GameEvent::new(EventType::UnitPlaced)
                        .actor(hero_entity)
                        .target(new_piece)
                        .to(target)
                        .meta("owner_hero_id", V::Hero(hero))
                });
                return StepResult::then(vec![
                    Step::SpawnHeroPiece(SpawnHeroPiece {
                        max_count: self.max_count - 1,
                        ..*self
                    })
                    .into(),
                ]);
            }
            _ => {}
        }
        let name = V::UnitName(st.hero_entity(self.hero));
        st.ask(
            Request::new(
                ReqKind::SelectHex,
                Player::Hero(self.hero),
                Prompt::with(
                    "Spawn another {}? ({} in supply)",
                    &[name, V::Int(supply as i32)],
                ),
                valid.into_iter().map(Sel::Hex).collect(),
            )
            .skippable(true),
        )
    }

    /// `_valid_hexes`: as casas a até `radius` (pela topologia) da peça que age, sem obstáculo para
    /// quem age; na ordem de `board.tiles` do Python.
    fn valid_hexes(&self, game: &Game, st: &State) -> Vec<Hex> {
        let Some(origin) = st.hero_pos(self.hero) else {
            return Vec::new();
        };
        let origin_hex = game.board.tile(origin).hex;
        let actor = st.current_actor.unwrap_or(st.hero_entity(self.hero));
        game.board
            .py_order
            .iter()
            .copied()
            .filter(|&t| t != origin)
            .filter(|&t| {
                topology::distance(game, st, origin_hex, game.board.tile(t).hex, &[])
                    <= i32::from(self.radius)
            })
            .filter(|&t| !rules::is_obstacle_for_actor(game, st, t, Some(actor)))
            .map(|t| game.board.tile(t).hex)
            .collect()
    }
}

impl RemoveHeroPiece {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        if game.heroes[self.hero as usize].pieces.is_empty() {
            return StepResult::done();
        }
        let pieces = st.piece_ids(game, self.hero);
        if self.mode == RemoveMode::AllOthers {
            let keep = st
                .acting_piece
                .filter(|p| pieces.contains(p))
                .or_else(|| pieces.first().copied());
            for &p in pieces.iter().filter(|&&p| Some(p) != keep) {
                self.remove_piece(p, game, st);
            }
            return StepResult::done();
        }
        if pieces.len() <= self.min_remaining as usize {
            return StepResult::done();
        }
        match base.pending.take() {
            Some(Sel::Choice(Choice::Skip)) => return StepResult::done(),
            Some(Sel::Entity(p)) if pieces.contains(&p) => {
                self.remove_piece(p, game, st);
                let again = (self.mode == RemoveMode::ChooseAny)
                    .then(|| Step::RemoveHeroPiece(*self).into())
                    .into_iter()
                    .collect();
                return StepResult::then(again);
            }
            _ => {}
        }
        let mut options: Vec<Sel> = pieces.iter().map(|&p| Sel::Entity(p)).collect();
        options.push(Sel::Choice(Choice::Skip));
        st.ask(
            Request::new(
                ReqKind::SelectUnit,
                Player::Hero(self.hero),
                Prompt::with(
                    "Remove one of you? ({} in play)",
                    &[V::Int(pieces.len() as i32)],
                ),
                options,
            )
            .skippable(true),
        )
    }

    /// `remove_piece`: os marcadores postos na peça voltam à reserva, a peça sai do tabuleiro (sem
    /// derrota nem recompensa) e, se era a que age, solta-se.
    fn remove_piece(&self, piece: EntityId, game: &Game, st: &mut State) {
        let from = st.pos[piece as usize].map(|t| game.board.tile(t).hex);
        for m in st.markers.iter_mut() {
            if m.is_some_and(|m| m.target == piece) {
                *m = None;
            }
        }
        st.remove(piece);
        if st.acting_piece == Some(piece) {
            st.acting_piece = None;
        }
        let (hero, hero_entity) = (self.hero, st.hero_entity(self.hero));
        st.emit(|| {
            GameEvent::new(EventType::UnitRemoved)
                .actor(hero_entity)
                .target(piece)
                .from(from)
                .meta("owner_hero_id", V::Hero(hero))
                .meta("voluntary", Meta::from(true))
        });
    }
}

/// `RazzleMirroredPushStep(hero_id, max_distance)`: empurra uma unidade ao lado da peça que age e
/// anda a peça, para o lado oposto, a distância que o empurrão de fato deu. A distância escolhida
/// é uma intenção: obstáculo, borda e topologia param o empurrado antes, e a peça precisa poder
/// andar exatamente essa distância de volta.
#[derive(Copy, Clone, Debug)]
pub struct RazzleMirroredPush {
    pub hero: u8,
    pub max_distance: u8,
    pub selected: Option<EntityId>,
}

/// `_PushPreview` mais o destino do espelho (`legal[distance] = (preview, mirror_dest)`).
#[derive(Copy, Clone)]
struct Legal {
    distance: u8,
    moved: u8,
    mirror: Option<Hex>,
}

impl RazzleMirroredPush {
    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let mandatory = !base.optional;
        let actor_piece = st.board_actor(st.hero_entity(self.hero));
        let Some(actor_tile) = st.position(actor_piece) else {
            return StepResult::abort_if(mandatory);
        };
        let actor_hex = game.board.tile(actor_tile).hex;
        let pending = base.pending.take();
        if self.selected.is_none() {
            let targets = self.valid_targets(game, st, actor_piece, actor_hex);
            if targets.is_empty() {
                return StepResult::abort_if(mandatory);
            }
            match pending {
                Some(Sel::Entity(t)) if targets.contains(&t) => self.selected = Some(t),
                _ => return self.target_request(st, targets),
            }
            // O Python lê a resposta do alvo e já segue para as distâncias: a próxima pergunta é
            // a de distância, na mesma passada.
            return self.after_target(base, game, st, actor_piece, actor_hex, None);
        }
        self.after_target(base, game, st, actor_piece, actor_hex, pending)
    }

    fn after_target(
        &mut self,
        base: &Base,
        game: &Game,
        st: &mut State,
        actor_piece: EntityId,
        actor_hex: Hex,
        pending: Option<Sel>,
    ) -> StepResult {
        let Some(target) = self.selected else {
            return StepResult::abort_if(!base.optional);
        };
        let legal = self.legal_distances(game, st, actor_piece, actor_hex, target);
        if legal.is_empty() {
            return StepResult::abort_if(!base.optional);
        }
        match pending {
            Some(Sel::Int(d)) => {
                if let Some(l) = legal.iter().find(|l| i64::from(l.distance) == d) {
                    let mut steps: Vec<Frame> = Vec::new();
                    if l.distance > 0 {
                        st.ctx.set(Key::RazzleMirrorTarget, Val::Entity(target));
                        steps.push(
                            Step::PushUnit {
                                target_key: Key::RazzleMirrorTarget,
                                distance_key: None,
                                distance: i32::from(l.distance),
                                collision_key: None,
                                source_key: None,
                                ignore_obstacles: false,
                            }
                            .into(),
                        );
                    }
                    if l.moved > 0
                        && let Some(dest) = l.mirror
                    {
                        st.ctx.set(Key::RazzleMirrorDest, Val::Hex(dest));
                        steps.push(
                            MoveUnit {
                                unit: crate::engine::UnitRef::Id(actor_piece),
                                destination_key: Key::RazzleMirrorDest,
                                range: i32::from(l.moved),
                                is_movement_action: false,
                                ..Default::default()
                            }
                            .into(),
                        );
                    }
                    return StepResult::then(steps);
                }
            }
            _ => {}
        }
        // A resposta que não é número ("int(selection)" falha) e a que não é legal pedem de novo.
        let options = legal
            .iter()
            .map(|l| Sel::Int(i64::from(l.distance)))
            .collect();
        st.ask(Request::new(
            ReqKind::SelectNumber,
            Player::Hero(self.hero),
            Prompt::new("Choose push distance"),
            options,
        ))
    }

    fn target_request(&self, st: &mut State, targets: Vec<EntityId>) -> StepResult {
        st.ask(Request::new(
            ReqKind::SelectUnit,
            Player::Hero(self.hero),
            Prompt::new("Select an adjacent unit to push"),
            targets.into_iter().map(Sel::Entity).collect(),
        ))
    }

    /// `_valid_targets`: as unidades (herói, peça, lacaio) ao lado da peça que age, na ordem das
    /// chaves de `entity_locations`, que podem ser alvo, empurradas e não são imunes a quem age.
    fn valid_targets(
        &self,
        game: &Game,
        st: &State,
        actor_piece: EntityId,
        actor_hex: Hex,
    ) -> Vec<EntityId> {
        let actor = st.current_actor.unwrap_or(st.hero_entity(self.hero));
        let immunity = Filter::Immunity.bind(game, st);
        let mut out = Vec::new();
        for e in st.board_order() {
            if e == actor_piece || !st.entities[e as usize].kind.is_unit() {
                continue;
            }
            let Some(tile) = st.position(e) else { continue };
            let hex = game.board.tile(tile).hex;
            if !topology::are_adjacent(game, st, actor_hex, hex, &[])
                || !active::can_be_targeted(game, st, actor, e)
                || !rules::can_be_displaced(game, st, e, actor, DisplacementType::Push)
                || !immunity.check(game, st, Cand::Entity(e))
            {
                continue;
            }
            out.push(e);
        }
        out
    }

    /// `_legal_distances`: de 0 até `max_distance`, as que o empurrão dá e a peça acompanha.
    fn legal_distances(
        &self,
        game: &Game,
        st: &State,
        actor_piece: EntityId,
        actor_hex: Hex,
        target: EntityId,
    ) -> Vec<Legal> {
        let mut legal = Vec::new();
        for distance in 0..=self.max_distance {
            let Some((moved, dir)) = self.preview_push(game, st, actor_hex, target, distance)
            else {
                continue;
            };
            let mirror = self.mirror_destination(game, st, actor_piece, actor_hex, dir, moved);
            if moved == 0 || mirror.is_some() {
                legal.push(Legal {
                    distance,
                    moved,
                    mirror,
                });
            }
        }
        legal
    }

    /// `_preview_push`: quantas casas o empurrão de `distance` anda de fato, e a direção.
    fn preview_push(
        &self,
        game: &Game,
        st: &State,
        source: Hex,
        target: EntityId,
        distance: u8,
    ) -> Option<(u8, usize)> {
        let target_tile = st.position(target)?;
        let target_hex = game.board.tile(target_tile).hex;
        let dir = source.direction_to(target_hex)?;
        let actor = st.current_actor.unwrap_or(target);
        let mut path: Vec<TileId> = vec![target_tile];
        for _ in 0..distance {
            let prev = game.board.tile(*path.last()?).hex;
            let next_hex = prev.neighbor(dir);
            let Some(next) = game.board.tile_at(next_hex) else {
                break;
            };
            if !topology::are_connected(game, st, prev, next_hex, &[target]) {
                break;
            }
            if rules::is_obstacle_for_actor(game, st, next, Some(actor)) {
                if rules::is_passable_token(st, next) {
                    path.push(next);
                    continue;
                }
                break;
            }
            path.push(next);
        }
        while path.len() > 1 && rules::is_passable_token(st, *path.last()?) {
            path.pop();
        }
        Some(((path.len() - 1) as u8, dir))
    }

    /// `_mirror_destination`: a casa onde a peça para depois de andar `distance` na direção
    /// oposta, ou `None` se não pode ser movida, não pode andar tanto ou o caminho não está livre.
    fn mirror_destination(
        &self,
        game: &Game,
        st: &State,
        actor_piece: EntityId,
        actor_hex: Hex,
        push_dir: usize,
        distance: u8,
    ) -> Option<Hex> {
        if distance == 0 {
            return None;
        }
        let actor = st.current_actor.unwrap_or(st.hero_entity(self.hero));
        if !rules::can_be_displaced(game, st, actor_piece, actor, DisplacementType::Move)
            || !rules::can_move(game, st, actor_piece, i32::from(distance), false)
        {
            return None;
        }
        let dir = (push_dir + 3) % 6;
        let mut current = actor_hex;
        for _ in 0..distance {
            let next_hex = current.neighbor(dir);
            let next = game.board.tile_at(next_hex)?;
            if !topology::are_connected(game, st, current, next_hex, &[actor_piece])
                || rules::is_obstacle_for_actor(game, st, next, Some(actor))
            {
                return None;
            }
            current = next_hex;
        }
        Some(current)
    }
}
