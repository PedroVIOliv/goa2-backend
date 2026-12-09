//! Passos do livro de feitiços do Gydion. Referência: `goa2/engine/steps/spells.py` e
//! `RestoreSpentLifeCounterStep` (`steps/combat.py`).
//!
//! Só um herói da partida tem feitiços (o dono do livro, `Game::spellbook_owner`); quem lança pode
//! ser outro (a Mind Grip da NebKher copia uma carta do Gydion). Um feitiço está no livro
//! (`SPELLBOOK`, virado para baixo, só o dono o vê) ou fora dele (`OUTSIDE_SPELLBOOK`, virado
//! para cima, gasto). Tudo aqui é raro e vive fora do caminho quente.

use crate::data::{Action, CardState};
use crate::domain::state::{CardId, Game, State};
use crate::domain::wire::{EventType, GameEvent, Meta, Prompt, V};
use crate::engine::combat::{Victory, Winner};
use crate::engine::context::{Key, Val};
use crate::engine::steps::Step;
use crate::engine::steps::cards::{CardSource, PerformCardAction};
use crate::engine::{
    Base, Choice, Frame, OptionInfo, Player, ReqKind, Request, Sel, StepResult, probe,
};

impl Game {
    /// `get_spellbook_owner`: o herói da partida que tem feitiços, se houver.
    pub fn spellbook_owner(&self) -> Option<u8> {
        self.heroes
            .iter()
            .position(|h| !h.spells.is_empty())
            .map(|h| h as u8)
    }
}

/// `hero.spellbook`: os feitiços preparados (no livro), na ordem das cartas do herói.
pub fn prepared(game: &Game, st: &State, owner: u8) -> Vec<CardId> {
    game.heroes[owner as usize]
        .spells
        .clone()
        .filter(|&c| st.cards[c as usize].state == CardState::Spellbook)
        .collect()
}

/// `PerformCardActionStep(card_key="cast_spell_id", card_owner_key="spell_owner_id",
/// hero_id=caster, suppress_after_resolve_card=True)`: a ação do feitiço lançado.
fn perform_cast_spell(caster: u8) -> Frame {
    Step::PerformCardAction(Box::new(PerformCardAction {
        card: CardSource::Key(Key::CastSpellId),
        card_owner_key: Key::SpellOwnerId,
        performer: caster,
        token_type_override: None,
        skip_markers: false,
        suppress_after_resolve_card: true,
    }))
    .into()
}

/// `_revealed_spell_options`: quem escolhe vê os feitiços preparados mesmo que não sejam dele
/// (a NebKher copiando uma carta do Gydion que lança ou remove feitiços). O texto é o nome.
fn spell_request(
    caster: u8,
    prompt: Prompt,
    eligible: &[CardId],
    can_skip: bool,
    st: &mut State,
) -> StepResult {
    let request = Request::new(
        ReqKind::SelectCard,
        Player::Hero(caster),
        prompt,
        eligible.iter().map(|&c| Sel::Card(c)).collect(),
    )
    .skippable(can_skip)
    .live(st, |r| {
        r.info(eligible.iter().map(|&c| {
            // `_revealed_spell_options`: o feitiço preparado se mostra a quem escolhe, mesmo
            // não sendo dele; a marca avisa que a revelação é de propósito (o tradutor do
            // bot só aceita carta escondida com ela). Não vai ao frontend: o `SELECT_CARD`
            // só leva os ids.
            OptionInfo::new(Prompt::with("{}", &[V::CardName(c)]))
                .meta("revealed_to_chooser", V::Bool(true))
        }))
    });
    st.ask(request)
}

/// `_spell_does_more`: lançar um feitiço só para segurar ou limpar o gasta à toa.
fn spell_does_more(request: &Request) -> bool {
    request.kind != ReqKind::ChooseAction
        || request
            .options
            .iter()
            .any(|o| !matches!(o, Sel::Action(Action::Hold | Action::Clear)))
}

/// `CastSpellStep`: gasta um feitiço preparado dos permitidos e faz a ação dele.
#[derive(Clone, Debug)]
pub struct CastSpell {
    /// `allowed_spell_ids`, como cartas do dono do livro.
    pub allowed: Vec<CardId>,
    /// `caster_id`: quem lança e escolhe.
    pub caster: u8,
}

impl CastSpell {
    pub fn resolve(&self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        let Some(owner) = game.spellbook_owner() else {
            return StepResult::done();
        };
        let mut eligible: Vec<CardId> = prepared(game, st, owner)
            .into_iter()
            .filter(|c| self.allowed.contains(c))
            .collect();
        if eligible.is_empty() {
            // Nenhum feitiço permitido preparado (a primeira rodada do Gydion): nada a escolher,
            // então o ensaio não oferece a ação. Só a oferta estreita.
            return StepResult::abort_if(st.probe_depth > 0);
        }
        let pending = base.pending.take();
        if pending.is_none() && st.probe_depth <= 1 {
            // Um feitiço cuja primeira escolha obrigatória não tem o que escolher (ataque sem alvo)
            // não pode ser lançado; sem nenhum lançável, a ação não pode ser feita
            // (`goa2.engine.probe`).
            let frame = Frame {
                base: base.clone(),
                step: Step::CastSpell(Box::new(self.clone())),
            };
            eligible.retain(|&c| {
                probe::choice_does_something_asking(
                    game,
                    st,
                    &frame,
                    Sel::Card(c),
                    None,
                    Some(spell_does_more),
                )
            });
            if eligible.is_empty() {
                return StepResult::abort();
            }
        }
        let selected = match pending {
            Some(Sel::Card(c)) if eligible.contains(&c) => c,
            _ => {
                return spell_request(
                    self.caster,
                    Prompt::new("Choose a prepared spell to cast"),
                    &eligible,
                    false,
                    st,
                );
            }
        };
        let inst = &mut st.cards[selected as usize];
        inst.set_state(CardState::OutsideSpellbook);
        inst.facedown = false;
        let owner_entity = st.hero_entity(owner);
        st.ctx.set(Key::SpellOwnerId, Val::Entity(owner_entity));
        st.ctx.set(Key::CastSpellId, Val::Card(selected));
        let performed: Frame = if game.cards[selected as usize].id == "wish" {
            Step::WishSequence {
                caster: self.caster,
                started: false,
                required: 3,
                perform_wish_action: true,
            }
            .into()
        } else {
            perform_cast_spell(self.caster)
        };
        let caster_entity = st.hero_entity(self.caster);
        let caster = self.caster;
        st.emit(|| {
            GameEvent::new(EventType::SpellCast)
                .actor(caster_entity)
                .meta("spell_id", V::Card(selected))
                .meta("owner_id", V::Hero(owner))
                .meta("caster_id", V::Hero(caster))
        });
        StepResult::then(vec![performed])
    }
}

/// `WishSequenceStep`: conta o Wish lançado, resolve outro feitiço preparado e só então confere a
/// vitória (o terceiro Wish). É fronteira de aborto de ação (`Step::is_abort_boundary`): o feitiço
/// escolhido resolve (ou falha) antes da conferência, e uma falha obrigatória dentro dele acaba o
/// feitiço aninhado, não esta conferência.
pub fn wish_sequence(
    caster: u8,
    started: &mut bool,
    required: u8,
    perform_wish_action: bool,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let me = st.hero_entity(caster);
    if !*started {
        *started = true;
        let count = {
            let hero = &mut st.heroes[caster as usize];
            hero.wish_cast_count = hero.wish_cast_count.saturating_add(1);
            hero.wish_cast_count
        };
        let nested: Frame = if perform_wish_action {
            st.ctx.set(Key::WishCastCountedCaster, Val::Entity(me));
            perform_cast_spell(caster)
        } else {
            let allowed = game
                .spellbook_owner()
                .map(|owner| {
                    prepared(game, st, owner)
                        .into_iter()
                        .filter(|&c| game.cards[c as usize].id != "wish")
                        .collect()
                })
                .unwrap_or_default();
            Step::CastSpell(Box::new(CastSpell { allowed, caster })).into()
        };
        st.emit(|| {
            GameEvent::new(EventType::WishCastCountChanged)
                .actor(me)
                .meta("count", i32::from(count))
                .meta("required", i32::from(required))
        });
        return StepResult {
            unfinished: true,
            new_steps: vec![nested],
            ..Default::default()
        };
    }
    if matches!(st.ctx.get(Key::WishCastCountedCaster), Some(Val::Entity(e)) if *e == me) {
        st.ctx.remove(Key::WishCastCountedCaster);
    }
    if st.heroes[caster as usize].wish_cast_count >= required {
        return StepResult::then(vec![
            Step::TriggerGameOver {
                winner: Winner::Team(game.heroes[caster as usize].team),
                condition: Victory::Wish,
            }
            .into(),
        ]);
    }
    StepResult::done()
}

/// `PrepareSpellbookStep`: todo feitiço gasto volta, virado para baixo, ao livro do dono, e os
/// efeitos dele acabam.
pub fn prepare_spellbook(game: &Game, st: &mut State) -> StepResult {
    let Some(owner) = game.spellbook_owner() else {
        return StepResult::done();
    };
    let mut returned: Vec<CardId> = game.heroes[owner as usize]
        .spells
        .clone()
        .filter(|&c| st.cards[c as usize].state == CardState::OutsideSpellbook)
        .collect();
    returned.sort_by(|&a, &b| game.cards[a as usize].id.cmp(&game.cards[b as usize].id));
    for &c in &returned {
        crate::engine::active::expire_by_card(st, c);
        let inst = &mut st.cards[c as usize];
        inst.set_state(CardState::Spellbook);
        inst.facedown = true;
    }
    let owner_entity = st.hero_entity(owner);
    let actor = st.current_actor.unwrap_or(owner_entity);
    let in_book = prepared(game, st, owner).len() as i32;
    st.emit(|| {
        GameEvent::new(EventType::SpellbookPrepared)
            .actor(actor)
            .meta(
                "returned_spell_ids",
                Meta::List(returned.iter().map(|&c| V::Card(c)).collect()),
            )
            .meta("spellbook_count", in_book)
    });
    StepResult::done()
}

/// `RemovePreparedSpellsStep` (Find Familiar): revela e tira até `max` feitiços preparados do
/// livro, um a um (pode parar). Tirar não é lançar: não faz a ação e não emite `SPELL_CAST`.
pub fn remove_prepared_spells(
    caster: u8,
    max: u8,
    removed: &mut Vec<CardId>,
    base: &mut Base,
    game: &Game,
    st: &mut State,
) -> StepResult {
    let Some(owner) = game.spellbook_owner() else {
        return StepResult::done();
    };
    if removed.len() >= usize::from(max) {
        return StepResult::done();
    }
    let mut eligible: Vec<CardId> = prepared(game, st, owner)
        .into_iter()
        .filter(|c| !removed.contains(c))
        .collect();
    if eligible.is_empty() {
        return StepResult::done();
    }
    let prompt = |removed: &[CardId]| {
        Prompt::with(
            "Find Familiar: remove up to three other prepared spells ({}/{})",
            &[V::Int(removed.len() as i32), V::Int(i32::from(max))],
        )
    };
    if let Some(answer) = base.pending.take() {
        if answer == Sel::Choice(Choice::Skip) {
            return StepResult::done();
        }
        let selected = match answer {
            Sel::Card(c) if eligible.contains(&c) => c,
            _ => return spell_request(caster, prompt(removed), &eligible, true, st),
        };
        let inst = &mut st.cards[selected as usize];
        inst.set_state(CardState::OutsideSpellbook);
        inst.facedown = false;
        removed.push(selected);
        let caster_entity = st.hero_entity(caster);
        st.emit(|| {
            GameEvent::new(EventType::SpellRemovedFromSpellbook)
                .actor(caster_entity)
                .meta("spell_id", V::Card(selected))
                .meta("owner_id", V::Hero(owner))
                .meta("caster_id", V::Hero(caster))
        });
        if removed.len() >= usize::from(max) {
            return StepResult::done();
        }
        eligible = prepared(game, st, owner);
        if eligible.is_empty() {
            return StepResult::done();
        }
    }
    spell_request(caster, prompt(removed), &eligible, true, st)
}
