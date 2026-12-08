//! Fichas no tabuleiro (colocar, tirar e mover) e marcadores. Referência:
//! `goa2/engine/steps/markers.py`.
//!
//! Sem a troca de tipo do Mind Grip (`effective_token_type`, de NebKher) e sem os efeitos presos
//! à ficha (`token_id`, de Min, Tali e Trinkets): entram com esses heróis.

use crate::data::Trigger;
use crate::domain::board::{Hex, TileId};
use crate::domain::state::{EntityId, EntityKind, Game, Marker, MarkerType, State, TokenType};
use crate::domain::wire::{EventType, GameEvent, Prompt, V};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Cand, Filter, UnitKind};
use crate::engine::rules;
use crate::engine::steps::movement::ctx_hex;
use crate::engine::steps::{SelectStep, Step, TargetType};
use crate::engine::{Frame, HeroRef, StepResult, UnitRef};
use crate::not_ported;

/// O tipo da ficha, se a entidade for uma.
pub fn token_type(st: &State, e: EntityId) -> Option<TokenType> {
    match st.entities[e as usize].kind {
        EntityKind::Token(t) => Some(t),
        _ => None,
    }
}

/// `_remove_token_from_board`: a ficha sai do tabuleiro e leva os efeitos presos a ela (os que
/// a têm como fonte ou como origem do escopo). Devolve de onde saiu e quantos efeitos levou;
/// `None` se ela não estava no tabuleiro.
pub fn remove_token_from_board(st: &mut State, token: EntityId) -> Option<(TileId, i32)> {
    let from = st.pos[token as usize]?;
    st.remove(token);
    let before = st.active_effects.len();
    st.active_effects
        .retain(|e| e.source != token && e.scope.origin != Some(token));
    Some((from, (before - st.active_effects.len()) as i32))
}

/// `RemoveTokenStep`: tira a ficha (`token_id` ou `token_key`). Sem ficha, nada acontece.
pub fn remove_token(token: UnitRef, game: &Game, st: &mut State) -> StepResult {
    let Some(token) = token.given(st).filter(|t| token_type(st, *t).is_some()) else {
        return StepResult::done();
    };
    let Some((from, removed)) = remove_token_from_board(st, token) else {
        return StepResult::done();
    };
    let actor = st.current_actor;
    st.emit(|| {
        GameEvent::new(EventType::TokenRemoved)
            .actor(actor)
            .target(token)
            .from(game.board.tile(from).hex)
            .meta("effects_removed", removed)
    });
    StepResult::done()
}

/// O `SelectStep` que escolhe qual ficha do tipo sai do tabuleiro para liberar o estoque
/// (`PlaceTokenStep` sem ficha livre e `_token_shortfall_removal_steps`).
pub fn overflow_select(token_type: TokenType, output_key: Key, owner: Option<Key>) -> SelectStep {
    SelectStep {
        skip_immunity_filter: true,
        skip_self_filter: true,
        override_player: owner.map(HeroRef::Key),
        ..SelectStep::new(
            TargetType::UnitOrToken,
            Prompt::with(
                "Select a {} token to remove from the board.",
                &[V::Token(token_type)],
            ),
            output_key,
            vec![
                Filter::UnitType(UnitKind::Token),
                Filter::TokenType(Some(token_type)),
            ],
        )
    }
}

/// `PlaceTokenStep`. Os padrões são os do Python (`PlaceToken::new`).
#[derive(Clone, Debug)]
pub struct PlaceToken {
    pub token_type: TokenType,
    pub hex_key: Key,
    /// `owner_id_key`: o dono; sem a chave (ou sem valor nela), quem age.
    pub owner_key: Option<Key>,
    /// Recebe a ficha colocada.
    pub output_key: Option<Key>,
    /// `existing_token_key`: recoloca esta ficha, que já está no tabuleiro, sem tirá-la (os
    /// efeitos presos a ela continuam).
    pub existing_token_key: Option<Key>,
    /// `is_immune_to_enemy_actions`.
    pub immune: bool,
}

impl PlaceToken {
    /// `PlaceTokenStep(token_type=..., hex_key=...)`.
    pub fn new(token_type: TokenType, hex_key: Key) -> PlaceToken {
        PlaceToken {
            token_type,
            hex_key,
            owner_key: None,
            output_key: None,
            existing_token_key: None,
            immune: false,
        }
    }

    pub fn resolve(&self, game: &Game, st: &mut State) -> StepResult {
        let Some(dest_hex) = ctx_hex(st, self.hex_key) else {
            return StepResult::done();
        };
        let Some(dest) = game.board.tile_at(dest_hex) else {
            not_ported!("PlaceTokenStep para fora do tabuleiro")
        };
        if st.occupant[dest as usize].is_some() {
            return StepResult::done();
        }
        let owner = self
            .owner_key
            .and_then(|k| st.ctx.entity(k))
            .or(st.current_actor);
        let hex = |t: TileId| game.board.tile(t).hex;
        let name = self.token_type.name();

        if let Some(existing) = self.existing_token_key.and_then(|k| st.ctx.entity(k)) {
            let Some(from) = st.pos[existing as usize]
                .filter(|_| token_type(st, existing) == Some(self.token_type))
            else {
                return StepResult::done();
            };
            if let Some(k) = self.output_key {
                st.ctx.set(k, Val::Entity(existing));
            }
            if from != dest {
                st.place(existing, dest);
                st.emit(|| {
                    GameEvent::new(EventType::TokenMoved)
                        .actor(owner)
                        .target(existing)
                        .from(hex(from))
                        .to(dest_hex)
                        .meta("token_type", name)
                        .meta("replaced", true)
                });
            }
            return StepResult::done();
        }

        let pool = &st.token_pool[self.token_type as usize];
        let Some(available) = pool.iter().copied().find(|t| st.pos[*t as usize].is_none()) else {
            if pool.is_empty() {
                return StepResult::done();
            }
            // Sem ficha livre: o dono tira uma do tabuleiro e o passo roda de novo.
            let remove: Frame = Step::RemoveToken {
                token: UnitRef::Key(Key::OverflowTokenToRemove),
            }
            .into();
            return StepResult::then(vec![
                overflow_select(self.token_type, Key::OverflowTokenToRemove, self.owner_key).into(),
                remove,
                self.clone().into(),
            ]);
        };

        if let Some(owner) = owner {
            let Some(h) = st.hero_of(owner) else {
                not_ported!("ficha de quem não é herói")
            };
            std::sync::Arc::make_mut(&mut st.entities)[available as usize].owner = Some(h);
        }
        std::sync::Arc::make_mut(&mut st.entities)[available as usize].immune = self.immune;
        st.place(available, dest);
        if let Some(k) = self.output_key {
            st.ctx.set(k, Val::Entity(available));
        }
        st.emit(|| {
            GameEvent::new(EventType::TokenPlaced)
                .actor(owner)
                .target(available)
                .to(dest_hex)
                .meta("token_type", name)
        });
        StepResult::done()
    }
}

/// `MoveTokenStep`: a ficha anda até `range` casas para a casa em `destination_key`. Movimento
/// inválido (ocupado, sem caminho, fora da linha) não acontece, sem abortar.
#[derive(Clone, Debug)]
pub struct MoveToken {
    pub token_key: Key,
    pub destination_key: Key,
    pub range: i32,
    pub pass_through: bool,
    pub force_straight_line: bool,
}

impl MoveToken {
    /// `MoveTokenStep(token_key=..., destination_key=..., range_val=...)`.
    pub fn new(token_key: Key, destination_key: Key, range: i32) -> MoveToken {
        MoveToken {
            token_key,
            destination_key,
            range,
            pass_through: false,
            force_straight_line: false,
        }
    }

    pub fn resolve(&self, game: &Game, st: &mut State) -> StepResult {
        let token = st
            .ctx
            .entity(self.token_key)
            .filter(|t| token_type(st, *t).is_some());
        let (Some(token), Some(dest_hex)) = (token, ctx_hex(st, self.destination_key)) else {
            return StepResult::done();
        };
        let Some(from) = st.pos[token as usize] else {
            return StepResult::done();
        };
        let Some(dest) = game.board.tile_at(dest_hex) else {
            not_ported!("MoveTokenStep para fora do tabuleiro")
        };
        if from == dest
            || st.occupant[dest as usize].is_some()
            || !rules::validate_movement_path(game, st, from, dest, self.range, self.pass_through)
        {
            return StepResult::done();
        }
        if self.force_straight_line
            && !(Filter::StraightLinePath {
                origin: Some(token),
                origin_key: None,
                pass_through: self.pass_through,
            })
            .bind(game, st)
            .check(game, st, Cand::Tile(dest))
        {
            return StepResult::done();
        }
        st.place(token, dest);
        let (actor, from_hex, range) = (st.current_actor, game.board.tile(from).hex, self.range);
        st.emit(|| {
            GameEvent::new(EventType::TokenMoved)
                .actor(actor)
                .target(token)
                .from(from_hex)
                .to(dest_hex)
                .meta("range", range)
        });
        StepResult::done()
    }
}

/// `_token_shortfall_removal_steps`: se o estoque livre não cobre `needed` fichas, o dono tira
/// do tabuleiro as que faltam (uma escolha e uma remoção por ficha), antes de qualquer colocação.
fn shortfall_removals(
    st: &State,
    token_type: TokenType,
    needed: usize,
    owner: Option<Key>,
) -> Vec<Frame> {
    let pool = &st.token_pool[token_type as usize];
    let on_board = pool
        .iter()
        .filter(|t| st.pos[**t as usize].is_some())
        .count();
    let free = pool.len() - on_board;
    let removals = needed.saturating_sub(free).min(on_board);
    let mut steps = Vec::with_capacity(2 * removals);
    for _ in 0..removals {
        steps.push(overflow_select(token_type, Key::OverflowTokenToRemove, owner).into());
        steps.push(
            Step::RemoveToken {
                token: UnitRef::Key(Key::OverflowTokenToRemove),
            }
            .into(),
        );
    }
    steps
}

/// `PlaceTokenTrailStep`: uma ficha em cada casa da linha reta da origem até o destino, com a
/// origem ("saiu de") e sem o destino ("chegou a"); nada se origem e destino são a mesma casa ou
/// não estão em linha reta. As casas de `excluded_hexes_key` (uma lista) ficam de fora. Se o
/// estoque não cobre, o dono tira as que faltam antes de colocar qualquer uma.
#[derive(Clone, Debug)]
pub struct PlaceTokenTrail {
    pub token_type: TokenType,
    pub origin_hex_key: Key,
    pub dest_key: Key,
    pub owner_key: Option<Key>,
    pub excluded_hexes_key: Option<Key>,
}

impl PlaceTokenTrail {
    pub fn resolve(&self, st: &mut State) -> StepResult {
        // As chaves onde a trilha guarda as casas para os `PlaceToken` que enfileira: o
        // `_trail_hex_{i}` do Python (a trilha mais longa, da Path of Flames, tem 4 casas).
        const HEX_KEYS: [Key; 4] = [
            Key::TrailHex0,
            Key::TrailHex1,
            Key::TrailHex2,
            Key::TrailHex3,
        ];
        let (Some(origin), Some(dest)) =
            (ctx_hex(st, self.origin_hex_key), ctx_hex(st, self.dest_key))
        else {
            return StepResult::done();
        };
        if origin == dest || !origin.is_straight_line(dest) {
            return StepResult::done();
        }
        let dist = origin.distance(dest) as i8;
        let (dq, dr) = ((dest.q - origin.q) / dist, (dest.r - origin.r) / dist);
        let excluded: Vec<Hex> = match self.excluded_hexes_key.and_then(|k| st.ctx.get(k)) {
            Some(Val::List(hexes)) => hexes
                .iter()
                .filter_map(|v| match v {
                    Val::Hex(h) => Some(*h),
                    _ => None,
                })
                .collect(),
            _ => Vec::new(),
        };
        let mut targets = Vec::with_capacity(HEX_KEYS.len());
        let mut current = origin;
        for _ in 0..dist {
            if !excluded.contains(&current) {
                targets.push(current);
            }
            current = Hex::new(current.q + dq, current.r + dr);
        }
        let removals = shortfall_removals(st, self.token_type, targets.len(), self.owner_key);
        if !removals.is_empty() {
            let mut steps = removals;
            steps.push(self.clone().into());
            return StepResult::then(steps);
        }
        let mut steps = Vec::with_capacity(targets.len());
        for (&key, hex) in HEX_KEYS.iter().zip(&targets) {
            st.ctx.set(key, Val::Hex(*hex));
            steps.push(
                PlaceToken {
                    owner_key: self.owner_key,
                    ..PlaceToken::new(self.token_type, key)
                }
                .into(),
            );
        }
        StepResult::then(steps)
    }
}

/// `PlaceMarkerStep`: o marcador vai para o alvo e sai de quem o tinha (cada tipo é um só).
pub fn place_marker(marker: MarkerType, target: UnitRef, value: i8, st: &mut State) -> StepResult {
    if st.ctx.truthy(Key::SkipMarkers) {
        not_ported!("PlaceMarkerStep com skip_markers (Mind Grip)");
    }
    let Some(target) = target.given(st) else {
        return StepResult::done();
    };
    let Some(source) = st.current_actor else {
        not_ported!("PlaceMarkerStep sem quem age (\"system\")")
    };
    st.markers[marker as usize] = Some(Marker {
        target,
        value,
        source: Some(source),
    });
    // `get_marker`: a primeira colocação cria a entrada, que a visão lista depois.
    if !st.marker_order.contains(&Some(marker))
        && let Some(slot) = st.marker_order.iter_mut().find(|s| s.is_none())
    {
        *slot = Some(marker);
    }
    st.ctx.set(Key::MarkerTargetId, Val::Entity(target));
    st.emit(|| {
        GameEvent::new(EventType::MarkerPlaced)
            .actor(source)
            .target(target)
            .meta("marker_type", marker.name())
            .meta("value", value as i32)
    });
    StepResult::then(vec![
        Step::CheckPassiveAbilities {
            trigger: Trigger::AfterPlaceMarker,
            hero: None,
        }
        .into(),
    ])
}

/// `RemoveMarkerStep`: o marcador volta à reserva. O Python avisa sempre que o marcador já
/// existiu (a entrada fica depois da primeira colocação), mesmo na reserva.
pub fn remove_marker(marker: MarkerType, st: &mut State) -> StepResult {
    st.markers[marker as usize] = None;
    if st.marker_order.contains(&Some(marker)) {
        st.emit(|| GameEvent::new(EventType::MarkerRemoved).meta("marker_type", marker.name()));
    }
    StepResult::done()
}
