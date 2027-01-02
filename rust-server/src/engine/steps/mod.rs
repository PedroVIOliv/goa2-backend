//! The steps. Each variant of `Step` is a Python `*Step` class, with the same name and the
//! same fields; each one's comment points to the reference file.

use crate::data::Trigger;
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::domain::wire::{EventType, GameEvent};
use crate::engine::context::{Key, Val};
use crate::engine::filters::{Cand, Filter};
use crate::engine::rules;
use crate::engine::steps::movement::{MoveSequence, MoveUnit};
use crate::engine::{
    Base, CardRef, Choice, Frame, HeroRef, Player, ReqKind, Request, Sel, StepResult, UnitRef,
};
pub mod cards;
pub mod json;
pub mod markers;
pub mod movement;
pub mod passives;
pub mod phases;
pub mod pieces;
pub mod runes;
pub mod selection;
pub mod spells;
pub mod utility;

pub use selection::{CardContainer, SelectStep, TargetType};

#[derive(Clone, Debug)]
pub enum Step {
    // steps/selection.py
    ResolveTieBreaker {
        tied: Vec<u8>,
    },
    // steps/cards.py
    ResolveCard {
        hero: u8,
    },
    ResolveCardText {
        card: CardId,
        hero: u8,
    },
    ResolvePreActionDiscard(cards::PreActionDiscard),
    /// `DiscardCardStep`: the card and the hero fixed or coming from the context.
    DiscardCard {
        card: CardRef,
        hero: HeroRef,
    },
    // steps/reactions.py
    ConfirmResolution {
        hero: u8,
    },
    // steps/phases.py
    FinalizeHeroTurn {
        hero: u8,
    },
    FindNextActor,
    /// `AdvanceTurnStep`: the end of the turn deferred by the closing steps.
    AdvanceTurn {
        expire: Vec<u16>,
    },
    // steps/combat.py
    RespawnHero {
        hero: u8,
    },
    ReturnMinionToZone {
        processed: Vec<EntityId>,
    },
    RespawnMinionAtHex(Box<crate::engine::end_phase::RespawnMinionAtHex>),
    CheckLanePush,
    AttackSequence(Box<crate::engine::combat::AttackSequence>),
    ResolveCombat {
        damage: i32,
        target_key: Key,
    },
    DefeatUnit {
        /// `victim_id`/`victim_key`: with no victim in the key, nothing happens (it does not fall back to whoever acts).
        victim: UnitRef,
        killer: Option<EntityId>,
        /// `assist_multiplier`: multiplies the assist coins (Python's default is 1).
        assist_multiplier: u8,
    },
    CheckTargetDefeated {
        target_key: Key,
        output_key: Key,
        by_actor: bool,
    },
    /// `SpendAdditionalLifeCounterStep`: the hero of the key spends `amount` more lives of the team.
    SpendAdditionalLifeCounter {
        victim_key: Key,
        amount: u8,
    },
    RemoveUnit {
        /// `unit_id`/`unit_key`: with no unit in the key, nothing happens.
        unit: UnitRef,
    },
    TriggerGameOver {
        winner: crate::engine::combat::Winner,
        condition: crate::engine::combat::Victory,
    },
    // steps/reactions.py
    ReactionWindow {
        target_key: Key,
    },
    ResolveDefenseText,
    ResolveOnBlockEffect,
    // steps/phases.py (2)
    RestoreActionType,
    // steps/effects.py
    /// `FinishedExpiringEffectStep`: marks the end of an effect's closing steps.
    FinishedExpiringEffect,
    // steps/utility.py
    CountAdjacentEnemies {
        output_key: Key,
        multiplier: i32,
        subtract: i32,
    },
    FlipTieBreakerCoin,
    LogMessage,
    SetContextFlag {
        key: Key,
        value: Val,
    },
    SetActor {
        actor: UnitRef,
        save_key: Option<Key>,
    },
    // steps/effects.py
    CheckPassiveAbilities {
        trigger: Trigger,
        hero: Option<u8>,
    },
    // steps/pieces.py
    ChooseActingPiece {
        hero: u8,
    },
    /// `SetActingPieceStep(hero_id, piece_key=...)`.
    SetActingPiece {
        hero: u8,
        piece_key: Key,
    },
    SpawnHeroPiece(pieces::SpawnHeroPiece),
    RemoveHeroPiece(pieces::RemoveHeroPiece),
    RazzleMirroredPush(pieces::RazzleMirroredPush),
    // steps/selection.py
    Select(Box<SelectStep>),
    // steps/movement.py
    ResolvePreActionMovement {
        hero: HeroRef,
    },
    MoveSequence(MoveSequence),
    MoveUnit(MoveUnit),
    /// `MinePathChoiceStep`: the actor chooses which mines to cross (`unit` is whoever moves).
    MinePathChoice {
        destination_key: Key,
        range: i32,
        unit: EntityId,
    },
    /// `DirectionalMoveUnitsStep`: the enemies of whoever acts in the radius move one tile in the
    /// chosen direction (in `direction_key`), all at once.
    DirectionalMoveUnits {
        direction_key: Key,
        radius: i32,
    },
    /// `TriggerMineStep`: the triggered mines leave the board; `victim` is whoever stepped on them.
    TriggerMine {
        mines: Vec<EntityId>,
        victim: EntityId,
    },
    /// `FastTravelSequenceStep`. `require_zone_change`: the destination must be in another zone
    /// ("travel to an adjacent zone"). `is_movement_action`: false when a card's text grants it.
    FastTravelSequence {
        unit: u8,
        require_zone_change: bool,
        is_movement_action: bool,
    },
    FastTravelUnit {
        unit: EntityId,
        destination_key: Key,
        require_zone_change: bool,
        is_movement_action: bool,
    },
    /// The clear actions (`_clear_steps`).
    Clear {
        hero: u8,
    },
    // Steps of the card effects (`steps/utility.rs`, `steps/movement.rs`, `steps/cards.rs`).
    // steps/utility.py
    RecordHex {
        /// `unit_id`/`unit_key`: with no unit in the key, nothing is stored.
        unit: UnitRef,
        output_key: Key,
    },
    CheckAdjacency {
        unit_a: EntityId,
        unit_b_key: Key,
        output_key: Key,
    },
    CheckContextCondition {
        input_key: Key,
        operator: crate::engine::steps::utility::Comparison,
        threshold: i64,
        output_key: Key,
    },
    CheckHeroDefeatedThisRound {
        output_key: Key,
    },
    /// `CheckUnitOnBoardStep` (`steps/utility.py`): `True` if the key's unit is still on the
    /// board, otherwise `None`.
    CheckUnitOnBoard {
        unit_key: Key,
        output_key: Key,
    },
    /// `CheckZoneChangeStep` (`steps/utility.py`): `True` if the key's unit is now in a
    /// zone different from the tile stored earlier, otherwise `None`.
    CheckZoneChange {
        unit_key: Key,
        before_hex_key: Key,
        output_key: Key,
    },
    /// `ComputeDistanceStep` (`steps/utility.py`): the distance from the unit to another unit or
    /// to the tile stored in `hex_key`; 0 if something is missing.
    ComputeDistance {
        unit: UnitRef,
        other: UnitRef,
        hex_key: Option<Key>,
        output_key: Key,
    },
    MayRepeatOnce(Box<crate::engine::steps::utility::MayRepeat>),
    Count(Box<utility::CountStep>),
    CollectUnits(Box<utility::CountStep>),
    ForEach(Box<utility::ForEach>),
    CheckUnitType {
        /// `unit_id`/`unit_key`: with no unit in the key, the result is `False`.
        unit: UnitRef,
        expected: crate::engine::filters::UnitKind,
        output_key: Key,
    },
    CheckUnitFilters {
        unit_key: Key,
        filters: Vec<Filter>,
        output_key: Key,
    },
    CheckDistance {
        unit_a: UnitRef,
        unit_b: UnitRef,
        operator: utility::Comparison,
        threshold: i32,
        output_key: Key,
    },
    ComputeHex {
        /// `None`: whoever acts.
        origin_key: Option<Key>,
        target_key: Key,
        scale: i32,
        output_key: Key,
    },
    AddContextValue {
        key: Key,
        amount: i64,
    },
    CombineBooleanContext {
        key_a: Key,
        key_b: Key,
        output_key: Key,
        /// `operation="AND"`; false is `"OR"`.
        and: bool,
    },
    RecordTarget {
        input_key: Key,
        output_list_key: Key,
    },
    // steps/selection.py
    MultiSelect(Box<selection::MultiSelect>),
    // steps/movement.py
    PushUnit {
        target_key: Key,
        distance_key: Option<Key>,
        distance: i32,
        /// `collision_output_key`: records here whether the push stopped at an obstacle or at the edge.
        collision_key: Option<Key>,
        /// `source_key`: where the push starts from (a token, for example); without the key or with no
        /// value in it, from whoever acts.
        source_key: Option<Key>,
        /// `ignore_obstacles`: crosses obstacles and stops on the last free tile.
        ignore_obstacles: bool,
    },
    /// `ResolveTurnStartHexStep` (`steps/movement.py`, Emmitt): the tile of the unit of `unit_key` at the
    /// turn change, if free, goes to `output_key`.
    ResolveTurnStartHex {
        unit_key: Key,
        output_key: Key,
    },
    SwapUnits {
        /// `unit_a_id`/`unit_a_key`: with no unit in the key, nothing happens.
        unit_a: UnitRef,
        /// `unit_b_id`/`unit_b_key`: likewise.
        unit_b: UnitRef,
    },
    /// `MoveTowardTargetStep` (`steps/movement.py`): moves in a straight line to the tile next to the
    /// tile of `target_hex_key`. `unit`: whoever moves (without `unit_id`, whoever acts).
    MoveTowardTarget {
        target_hex_key: Key,
        unit: UnitRef,
    },
    // steps/cards.py
    ForceDiscard {
        victim_key: Key,
        /// `immunity_source_id`: the victim immune to its actions does not discard.
        immunity_source: Option<EntityId>,
    },
    ForceDiscardOrDefeat {
        victim_key: Key,
        immunity_source: Option<EntityId>,
    },
    /// `ForceDiscardStep(card_is_basic=...)`: only the basic cards (`basic`) or only those that are not.
    ForceDiscardKind {
        victim_key: Key,
        basic: bool,
    },
    /// `ForceDiscardByColorStep`: the victim discards a card of the color, if it has one. The color is `color`
    /// or the one stored in `color_key`.
    ForceDiscardByColor {
        victim_key: Key,
        color: Option<crate::data::Color>,
        color_key: Option<Key>,
        output_key: Key,
    },
    /// `SwapCardStep`: swaps the turn's card (that of `source_key`, if any) with the target card, in the
    /// acting hero or in that of `hero_key`.
    SwapCard {
        target: CardRef,
        source_key: Option<Key>,
        hero_key: Option<Key>,
    },
    /// `SwapWithDeckCardStep`: the card in play `outgoing` goes back to the deck and the deck
    /// card stored in `incoming_key` takes its place.
    SwapWithDeckCard {
        hero: UnitRef,
        outgoing: CardRef,
        incoming_key: Key,
        facedown_if_from_discard_or_resolved: bool,
    },
    /// `StealCoinsStep`: takes coins from a hero and gives them to whoever acts.
    StealCoins {
        victim_key: Key,
        amount: u8,
        /// `amount_key`: the number stored in the key applies in place of `amount`.
        amount_key: Option<Key>,
        /// `output_key`: receives `True` if any coin was taken.
        output_key: Option<Key>,
    },
    // steps/selection.py
    /// `ChooseCardColorStep`: a player names one of the five card colors.
    ChooseCardColor {
        output_key: Key,
        /// `player_id_key`: who answers (without it, whoever acts).
        player_key: Option<Key>,
        prompt: &'static str,
    },
    GuessCardColor(selection::GuessCardColor),
    RevealAndResolveGuess(selection::RevealAndResolveGuess),
    // steps/utility.py
    /// `ValidateRepeatStep`: `can_repeat_action` of whoever acts into `output_key`, combined with
    /// `and_with_key` (`validation and key's value`).
    ValidateRepeat {
        and_with_key: Option<Key>,
        output_key: Key,
    },
    CountCards {
        /// `hero_id`/`hero_key`: without them (or with no value in the key), whoever acts.
        hero: UnitRef,
        card_container: CardContainer,
        output_key: Key,
    },
    GainCoins {
        hero_key: Key,
        amount: u8,
    },
    /// `GainItemStep` (`steps/cards.py`): an item of `stat` for the hero of the key.
    GainItem {
        hero_key: Key,
        stat: crate::data::Stat,
        amount: i8,
    },
    /// `CheckSoloWinStep` (`steps/cards.py`): with `threshold` coins or more, the hero of the key (or
    /// whoever acts) wins alone. Only Cutter's A Fistful of Coins.
    CheckSoloWin {
        hero_key: Key,
        threshold: u16,
    },
    // steps/effects.py
    OfferPassive(crate::engine::steps::passives::OfferPassive),
    MarkPassiveUsed {
        card: CardId,
        /// `active_effect_id`: the effect that grants the passive, when it is not the card's own.
        provider: Option<u16>,
    },
    // steps/effects.py
    CreateEffect(Box<crate::engine::active::CreateEffectStep>),
    /// `ScheduleJourneyReturnStep` (`steps/effects.py`, Hanu): the swapped enemy hero becomes immune
    /// for the turn and the swap back is scheduled for the end of it. `card` is the Journey card
    /// (`source_card_id`, set by `bind_effect_cards`).
    ScheduleJourneyReturn {
        enemy_key: Key,
        move_after: bool,
        card: CardId,
    },
    /// `ScheduleActionControlStep` (`steps/effects.py`, Hanu's ultimate).
    ScheduleActionControl {
        hero_key: Key,
    },
    /// `SetCardInitiativeStep` (`steps/cards.py`, Hanu's Hurry Up!): from rules version 3 on
    /// (`HURRY_UP_INITIATIVE_OVERRIDE`) an override on the card; before it the printed initiative is
    /// overwritten and a delayed trigger writes it back.
    SetCardInitiative {
        hero_key: Key,
        value: u8,
    },
    /// `RestoreCardInitiativeStep` (`steps/cards.py`): the delayed trigger of the old Hurry Up!, which
    /// writes the card's printed initiative back.
    RestoreCardInitiative {
        card: CardId,
        original: u8,
    },
    // steps/combat.py
    CheckMinionProtection {
        minion: EntityId,
        killer: Option<EntityId>,
        tried: Vec<u16>,
    },
    /// `RetrieveUnresolvedCardStep` (Emmitt, Alternative Timelines): the hero returns one of the
    /// two revealed cards to hand.
    RetrieveUnresolvedCard {
        hero: u8,
    },
    // steps/cards.py (without `retrieve_all_discarded`)
    RetrieveCard {
        card_key: Key,
        /// `hero_key`: whose the card is; without the key, whoever acts.
        hero_key: Option<Key>,
    },
    /// `RetrieveCardStep(hero_key=..., retrieve_all_discarded=True)`: the hero of the key takes
    /// back the whole discard, one card at a time, with `CARD_RETRIEVED` for each.
    RetrieveAllDiscarded {
        hero_key: Key,
    },
    /// `SwapItemCardStep` (`steps/cards.py`): the hero's item card swaps places with a
    /// card of the same level and color that has an item attribute (Ancestral Grace, Bird rune).
    SwapItemCard {
        hero_key: Key,
        item_card_key: Key,
        target_card_key: Key,
    },
    /// `ConvertCardToItemStep` (`steps/cards.py`): the card from the deck of `hero` stored in
    /// `card_key` becomes a permanent item (Min's Perfect Self).
    ConvertCardToItem {
        card_key: Key,
        hero: u8,
    },
    /// `ApplyAfterAttackCardTextStep` (`steps/utility.py`): the "after the attack" text of the
    /// resolved or discarded red card of `hero` (Min's Fast as Lightning).
    ApplyAfterAttackCardText {
        hero: u8,
    },
    /// `SnapshotAdjacentHeroesStep` (`steps/combat.py`), only with the `ENEMY` relation (the default and the
    /// only use): stores in `output_key` the enemy heroes of whoever acts next to the target
    /// (`target_key`) now and that are not immune to them.
    SnapshotAdjacentHeroes {
        target_key: Key,
        output_key: Key,
    },
    /// `PlaceRunesStep` (`steps/markers.py`): Snorri's 4 runes, one under each turn.
    PlaceRunes {
        hero: u8,
        placed: [Option<crate::data::Rune>; 4],
    },
    /// `ChooseRuneStep` (`steps/selection.py`).
    ChooseRune(Box<runes::ChooseRune>),
    /// `PerformPrimaryActionStep` (`steps/cards.py`): the primary action of another card, nested.
    PerformPrimaryAction {
        card_key: Key,
        /// `hero_id`: without it, whoever acts.
        hero: Option<u8>,
        exclude_target_key: Option<Key>,
    },
    /// `ForceDefenseCardMovementStep` (`steps/movement.py`): whoever defended (the key, or the
    /// context's `defender_id`) does, if able, the movement action of the card they defended with,
    /// in a straight line and the whole distance.
    ForceDefenseCardMovement {
        defender_key: Key,
    },
    /// `PerformCardActionStep` (`steps/cards.py`, NebKher's Mind Grip and Gydion's spells).
    /// Box: the fields do not fit in the `Step`'s 32 bytes, and the step is rare.
    PerformCardAction(Box<cards::PerformCardAction>),
    // steps/spells.py (Gydion)
    /// `CastSpellStep`: spends a prepared spell of the allowed ones and does its action.
    CastSpell(Box<spells::CastSpell>),
    /// `WishSequenceStep`: counts the Wish, resolves another spell and checks for victory. Action
    /// abort boundary.
    WishSequence {
        caster: u8,
        started: bool,
        required: u8,
        perform_wish_action: bool,
    },
    /// `PrepareSpellbookStep`: the spent spells go back to the owner's book.
    PrepareSpellbook,
    /// `RemovePreparedSpellsStep`: removes up to `max` prepared spells from the book (Find Familiar).
    RemovePreparedSpells {
        caster: u8,
        max: u8,
        removed: Vec<CardId>,
    },
    // steps/combat.py (Gydion)
    /// `RestoreSpentLifeCounterStep`: the team of `hero` recovers up to `amount` spent lives.
    RestoreSpentLifeCounter {
        hero: u8,
        amount: u8,
    },
    /// `SwapResolvedCardsStep` (`steps/cards.py`, NebKher): two resolved cards of a hero
    /// swap slots, without ending their effects.
    SwapResolvedCards {
        hero_key: Key,
        card_a_key: Key,
        card_b_key: Key,
    },
    /// `LaughStep` (`steps/effects.py`, NebKher): the diabolical laughter of whoever acts, after a YES/NO
    /// confirm; on YES stores `True` in `output_key` and fires the `AFTER_LAUGH` passives right away.
    Laugh {
        output_key: Key,
    },
    /// `RestoreActionContextStep` (`steps/phases.py`).
    RestoreActionContext {
        other_hero_action: bool,
    },
    /// `PlaceMarkerStep` (`steps/markers.py`).
    PlaceMarker {
        marker: crate::domain::state::MarkerType,
        /// `target_id` or `target_key`: with no target, nothing happens (it does not fall back to whoever acts).
        target: UnitRef,
        value: i8,
    },
    /// `RemoveMarkerStep` (`steps/markers.py`).
    RemoveMarker {
        marker: crate::domain::state::MarkerType,
    },
    /// `CoDirectionalDragStep` (`steps/movement.py`): the anchor goes to the chosen tile and the partner
    /// moves the same vector. The keys: anchor, partner, anchor's destination, partner's destination.
    CoDirectionalDrag {
        keys: [Key; 4],
        ignore_path_obstacles: bool,
        anchor_is_token: bool,
    },
    // End of the round (`src/engine/end_phase.rs`): steps/phases.py, steps/combat.py, steps/selection.py,
    // steps/cards.py, steps/movement.py
    EndPhase,
    MinionBattle,
    ChooseMinionRemoval {
        losing_team: crate::domain::board::Team,
        remaining_to_remove: u8,
        zone: crate::domain::board::ZoneId,
    },
    LanePush {
        lane: u8,
        losing_team: crate::domain::board::Team,
        target_zone: Option<crate::domain::board::ZoneId>,
        skip_wave_counter: bool,
    },
    EndPhaseCleanup,
    ResolveUpgrades,
    RoundReset,
    ResolveDisplacement {
        displacements: Vec<(EntityId, crate::domain::board::Hex)>,
    },
    PlaceUnit {
        unit: UnitRef,
        destination_key: Key,
        target_hex: Option<crate::domain::board::Hex>,
    },
    // steps/markers.py
    PlaceToken(markers::PlaceToken),
    PlaceTokenTrail(markers::PlaceTokenTrail),
    PlaceTokenBatch(markers::PlaceTokenBatch),
    PlaceTokensInLine(Box<markers::PlaceTokensInLine>),
    OfferRockUltimate(markers::OfferRockUltimate),
    RemoveToken {
        /// `token_id`/`token_key`: with no token in the key, nothing happens.
        token: UnitRef,
    },
    /// `PlaceTurretStep`: `owner` is the `owner_id` (without it, whoever acts).
    PlaceTurret {
        hex_key: Key,
        owner: Option<u8>,
        output_key: Option<Key>,
    },
    RemoveTurret {
        output_key: Option<Key>,
    },
    MoveToken(markers::MoveToken),
}

impl From<pieces::SpawnHeroPiece> for Step {
    fn from(p: pieces::SpawnHeroPiece) -> Step {
        Step::SpawnHeroPiece(p)
    }
}

impl From<pieces::RemoveHeroPiece> for Step {
    fn from(p: pieces::RemoveHeroPiece) -> Step {
        Step::RemoveHeroPiece(p)
    }
}

impl From<pieces::RazzleMirroredPush> for Step {
    fn from(p: pieces::RazzleMirroredPush) -> Step {
        Step::RazzleMirroredPush(p)
    }
}

impl From<crate::engine::end_phase::RespawnMinionAtHex> for Step {
    fn from(r: crate::engine::end_phase::RespawnMinionAtHex) -> Step {
        Step::RespawnMinionAtHex(Box::new(r))
    }
}

impl From<markers::PlaceToken> for Step {
    fn from(p: markers::PlaceToken) -> Step {
        Step::PlaceToken(p)
    }
}

impl From<markers::PlaceTokenTrail> for Step {
    fn from(p: markers::PlaceTokenTrail) -> Step {
        Step::PlaceTokenTrail(p)
    }
}

impl From<markers::PlaceTokenBatch> for Step {
    fn from(p: markers::PlaceTokenBatch) -> Step {
        Step::PlaceTokenBatch(p)
    }
}

impl From<markers::PlaceTokensInLine> for Step {
    fn from(p: markers::PlaceTokensInLine) -> Step {
        Step::PlaceTokensInLine(Box::new(p))
    }
}

impl From<markers::OfferRockUltimate> for Step {
    fn from(o: markers::OfferRockUltimate) -> Step {
        Step::OfferRockUltimate(o)
    }
}

impl From<markers::MoveToken> for Step {
    fn from(m: markers::MoveToken) -> Step {
        Step::MoveToken(m)
    }
}

impl From<SelectStep> for Step {
    fn from(s: SelectStep) -> Step {
        Step::Select(Box::new(s))
    }
}

impl From<crate::engine::combat::AttackSequence> for Step {
    fn from(a: crate::engine::combat::AttackSequence) -> Step {
        Step::AttackSequence(Box::new(a))
    }
}

impl From<MoveSequence> for Step {
    fn from(m: MoveSequence) -> Step {
        Step::MoveSequence(m)
    }
}

impl From<MoveUnit> for Step {
    fn from(m: MoveUnit) -> Step {
        Step::MoveUnit(m)
    }
}

impl From<crate::engine::steps::utility::MayRepeat> for Step {
    fn from(m: crate::engine::steps::utility::MayRepeat) -> Step {
        Step::MayRepeatOnce(Box::new(m))
    }
}

impl From<crate::engine::active::CreateEffectStep> for Step {
    fn from(c: crate::engine::active::CreateEffectStep) -> Step {
        Step::CreateEffect(Box::new(c))
    }
}

impl From<utility::CountStep> for Step {
    fn from(c: utility::CountStep) -> Step {
        Step::Count(Box::new(c))
    }
}

impl From<utility::ForEach> for Step {
    fn from(f: utility::ForEach) -> Step {
        Step::ForEach(Box::new(f))
    }
}

impl From<selection::MultiSelect> for Step {
    fn from(m: selection::MultiSelect) -> Step {
        Step::MultiSelect(Box::new(m))
    }
}

impl Step {
    /// `DefeatUnitStep(victim_id=..., killer_id=...)`, with Python's defaults.
    pub fn defeat(victim: EntityId, killer: Option<EntityId>) -> Step {
        Step::DefeatUnit {
            victim: UnitRef::Id(victim),
            killer,
            assist_multiplier: 1,
        }
    }

    /// What the step records when `active_if` or `skip_if` skip it (Python's `should_skip`):
    /// the count 0, the empty list, and `MoveUnit` removes the success mark. The rest does nothing.
    pub fn on_skip(&self, st: &mut State) {
        match self {
            Step::Count(c) => st.ctx.set(c.output_key, Val::Int(0)),
            Step::CollectUnits(c) => st.ctx.set(c.output_key, Val::List(Vec::new())),
            Step::MultiSelect(m) => st.ctx.set(m.output_key, Val::List(Vec::new())),
            Step::CountCards { output_key, .. } => st.ctx.set(*output_key, Val::Int(0)),
            Step::MoveUnit(m) => {
                if let Some(k) = m.success_key {
                    st.ctx.remove(k);
                }
            }
            _ => {}
        }
    }

    /// Boundary where an action's abort stops (`_clear_to_finalize`).
    pub fn is_abort_boundary(&self) -> bool {
        matches!(
            self,
            Step::ConfirmResolution { .. }
                | Step::FinalizeHeroTurn { .. }
                | Step::FinishedExpiringEffect
                | Step::WishSequence { .. }
        )
    }

    pub fn resolve(&mut self, base: &mut Base, game: &Game, st: &mut State) -> StepResult {
        match self {
            Step::ResolveTieBreaker { tied } => {
                selection::resolve_tie_breaker(tied, base, game, st)
            }
            Step::ResolveCard { hero } => cards::resolve_card(*hero, base, game, st),
            Step::ResolveCardText { card, hero } => {
                cards::resolve_card_text(*card, *hero, game, st)
            }
            Step::ResolvePreActionDiscard(p) => p.resolve(game, st),
            Step::DiscardCard { card, hero } => match (card.resolve(st), hero.resolve(st)) {
                (Some(c), Some(h)) => crate::engine::combat::discard_card(c, h, game, st),
                _ => StepResult::done(),
            },
            Step::AttackSequence(a) => a.resolve(base, game, st),
            Step::ResolveCombat { damage, target_key } => {
                crate::engine::combat::resolve_combat(*damage, *target_key, game, st)
            }
            Step::DefeatUnit {
                victim,
                killer,
                assist_multiplier,
            } => match victim.given(st) {
                Some(victim) => crate::engine::combat::defeat_unit(
                    victim,
                    *killer,
                    *assist_multiplier,
                    game,
                    st,
                ),
                None => StepResult::done(),
            },
            Step::CheckTargetDefeated {
                target_key,
                output_key,
                by_actor,
            } => utility::check_target_defeated(*target_key, *output_key, *by_actor, st),
            Step::SpendAdditionalLifeCounter { victim_key, amount } => {
                crate::engine::combat::spend_additional_life_counter(*victim_key, *amount, game, st)
            }
            Step::RemoveUnit { unit } => {
                let Some(unit) = unit.given(st) else {
                    return StepResult::done();
                };
                // The event comes out even if the unit is already off the board (with no tile).
                let from = st.pos[unit as usize];
                st.remove(unit);
                st.emit(|| {
                    GameEvent::new(EventType::UnitRemoved)
                        .target(unit)
                        .from(from.map(|t| game.board.tile(t).hex))
                });
                StepResult::done()
            }
            Step::TriggerGameOver { winner, condition } => {
                crate::engine::combat::trigger_game_over(*winner, *condition, st)
            }
            Step::ReactionWindow { target_key } => {
                crate::engine::combat::reaction_window(*target_key, base, game, st)
            }
            Step::ResolveDefenseText => crate::engine::combat::resolve_defense_text(game, st),
            Step::ResolveOnBlockEffect => crate::engine::combat::resolve_on_block(game, st),
            Step::RestoreActionType => {
                if let Some(Val::List(mut stack)) = st.ctx.remove(Key::ActionTypeStack) {
                    if let Some(prev) = stack.pop() {
                        st.ctx.set(Key::CurrentActionType, prev);
                    }
                    st.ctx.set(Key::ActionTypeStack, Val::List(stack));
                }
                StepResult::done()
            }
            Step::SetActor { actor, save_key } => {
                crate::engine::combat::set_actor(*actor, *save_key, st)
            }
            Step::ConfirmResolution { hero } => {
                if st.ctx.get(Key::RollbackFrozen).is_some_and(Val::truthy)
                    || st
                        .ctx
                        .get(Key::RollbackReanchorPending)
                        .is_some_and(Val::truthy)
                {
                    return StepResult::done();
                }
                if base.pending.take() == Some(Sel::Choice(Choice::Confirm)) {
                    return StepResult::done();
                }
                st.ask(Request::new(
                    ReqKind::ChooseAction,
                    Player::Hero(*hero),
                    "Confirm your action.",
                    vec![Sel::Choice(Choice::Confirm)],
                ))
            }
            Step::FinalizeHeroTurn { hero } => phases::finalize_hero_turn(*hero, game, st),
            Step::AdvanceTurn { expire } => {
                crate::engine::phases::advance_turn(game, st, expire);
                StepResult::done()
            }
            Step::FinishedExpiringEffect => StepResult::done(),
            Step::FindNextActor => {
                crate::engine::phases::resolve_next_action(game, st);
                StepResult::done()
            }
            Step::RespawnHero { hero } => {
                crate::engine::end_phase::respawn_hero(*hero, base, game, st)
            }
            Step::RespawnMinionAtHex(r) => r.resolve(base, game, st),
            Step::ReturnMinionToZone { processed } => {
                crate::engine::end_phase::return_minion_to_zone(processed, base, game, st)
            }
            Step::CheckLanePush => crate::engine::end_phase::check_lane_push(game, st),
            Step::FlipTieBreakerCoin => {
                let team = st.tie_breaker.other();
                st.tie_breaker = team;
                // `coin_face`: the coin in blue's favor shows the blue face; in red's, the orange one.
                let face = match team {
                    crate::domain::board::Team::Blue => "BLUE",
                    crate::domain::board::Team::Red => "ORANGE",
                };
                st.emit(|| {
                    GameEvent::new(EventType::TieBreakerFlipped)
                        .meta("tie_breaker_team", team)
                        .meta("coin_face", face)
                });
                StepResult::done()
            }
            Step::LogMessage => StepResult::done(),
            Step::SetContextFlag { key, value } => {
                st.ctx.set(*key, value.clone());
                StepResult::done()
            }
            Step::CheckPassiveAbilities { trigger, hero } => {
                passives::check_passive_abilities(*trigger, *hero, game, st)
            }
            Step::ChooseActingPiece { hero } => pieces::choose_acting_piece(*hero, base, game, st),
            Step::SetActingPiece { hero, piece_key } => {
                pieces::set_acting_piece(*hero, *piece_key, base, game, st)
            }
            Step::SpawnHeroPiece(p) => p.resolve(base, game, st),
            Step::RemoveHeroPiece(p) => p.resolve(base, game, st),
            Step::RazzleMirroredPush(p) => p.resolve(base, game, st),
            Step::ResolvePreActionMovement { hero } => {
                movement::resolve_pre_action_movement(*hero, st)
            }
            Step::Select(s) => s.resolve(base, game, st),
            Step::MoveSequence(m) => m.resolve(base.optional, game, st),
            Step::MoveUnit(m) => m.resolve(base, game, st),
            Step::MinePathChoice {
                destination_key,
                range,
                unit,
            } => movement::mine_path_choice(*destination_key, *range, *unit, base, game, st),
            Step::TriggerMine { mines, .. } => movement::trigger_mine(mines, game, st),
            Step::DirectionalMoveUnits {
                direction_key,
                radius,
            } => movement::directional_move_units(*direction_key, *radius, game, st),
            Step::FastTravelSequence {
                unit,
                require_zone_change,
                is_movement_action,
            } => {
                let actor = st.board_actor(st.hero_entity(*unit));
                let (require_zone_change, is_movement_action) =
                    (*require_zone_change, *is_movement_action);
                if !rules::can_fast_travel(game, st, actor, is_movement_action) {
                    return StepResult::done();
                }
                let unit_step = Frame {
                    base: Base {
                        optional: true,
                        ..Default::default()
                    },
                    step: Step::FastTravelUnit {
                        unit: actor,
                        destination_key: Key::TargetHex,
                        require_zone_change,
                        is_movement_action,
                    },
                };
                if st.ctx.get(Key::TargetHex).is_some_and(Val::truthy) {
                    return StepResult::then(vec![unit_step]);
                }
                let select = SelectStep::hex(
                    "Select Fast Travel Destination",
                    Key::TargetHex,
                    vec![Filter::FastTravelDestination {
                        unit: Some(actor),
                        require_zone_change,
                        is_movement_action,
                    }],
                );
                StepResult::then(vec![
                    Frame {
                        base: Base {
                            optional: true,
                            ..Default::default()
                        },
                        step: Step::Select(Box::new(select)),
                    },
                    unit_step,
                ])
            }
            Step::FastTravelUnit {
                unit,
                destination_key,
                require_zone_change,
                is_movement_action,
            } => {
                let Some(Val::Hex(dest)) = st.ctx.get(*destination_key).cloned() else {
                    return StepResult::done();
                };
                let Some(t) = game.board.tile_at(dest) else {
                    return StepResult::done();
                };
                let bound = Filter::FastTravelDestination {
                    unit: Some(*unit),
                    require_zone_change: *require_zone_change,
                    is_movement_action: *is_movement_action,
                }
                .bind(game, st);
                if !bound.check(game, st, Cand::Tile(t)) {
                    return StepResult::abort_if(!base.optional);
                }
                let (unit, from) = (*unit, st.pos[*unit as usize]);
                st.place(unit, t);
                // The frontend animates the fast travel through UNIT_PLACED.
                st.emit(|| {
                    GameEvent::new(EventType::UnitPlaced)
                        .actor(unit)
                        .from(from.map(|f| game.board.tile(f).hex))
                        .to(dest)
                });
                StepResult::done()
            }
            Step::Clear { hero } => crate::engine::steps::cards::clear(*hero, game, st),
            Step::RecordHex { unit, output_key } => {
                utility::record_hex(*unit, *output_key, game, st)
            }
            Step::CheckAdjacency {
                unit_a,
                unit_b_key,
                output_key,
            } => crate::engine::steps::utility::check_adjacency(
                *unit_a,
                *unit_b_key,
                *output_key,
                game,
                st,
            ),
            Step::CheckContextCondition {
                input_key,
                operator,
                threshold,
                output_key,
            } => crate::engine::steps::utility::check_context_condition(
                *input_key,
                *operator,
                *threshold,
                *output_key,
                st,
            ),
            Step::CheckZoneChange {
                unit_key,
                before_hex_key,
                output_key,
            } => utility::check_zone_change(*unit_key, *before_hex_key, *output_key, game, st),
            Step::ComputeDistance {
                unit,
                other,
                hex_key,
                output_key,
            } => utility::compute_distance((*unit, *other), *hex_key, *output_key, game, st),
            Step::CheckHeroDefeatedThisRound { output_key } => {
                let v = if st.heroes_defeated_this_round.is_empty() {
                    Val::None
                } else {
                    Val::Bool(true)
                };
                st.ctx.set(*output_key, v);
                StepResult::done()
            }
            Step::CheckUnitOnBoard {
                unit_key,
                output_key,
            } => utility::check_unit_on_board(*unit_key, *output_key, st),
            Step::MayRepeatOnce(m) => m.resolve(base, game, st),
            Step::Count(c) => c.count(game, st),
            Step::CountAdjacentEnemies {
                output_key,
                multiplier,
                subtract,
            } => utility::count_adjacent_enemies(*output_key, *multiplier, *subtract, game, st),
            Step::CollectUnits(c) => c.collect_units(game, st),
            Step::ForEach(f) => f.resolve(st),
            Step::CheckUnitType {
                unit,
                expected,
                output_key,
            } => utility::check_unit_type(*unit, *expected, *output_key, st),
            Step::CheckUnitFilters {
                unit_key,
                filters,
                output_key,
            } => utility::check_unit_filters(*unit_key, filters, *output_key, game, st),
            Step::CheckDistance {
                unit_a,
                unit_b,
                operator,
                threshold,
                output_key,
            } => utility::check_distance(
                (*unit_a, *unit_b),
                *operator,
                *threshold,
                *output_key,
                game,
                st,
            ),
            Step::ComputeHex {
                origin_key,
                target_key,
                scale,
                output_key,
            } => utility::compute_hex(*origin_key, *target_key, *scale, *output_key, game, st),
            Step::AddContextValue { key, amount } => utility::add_context_value(*key, *amount, st),
            Step::CombineBooleanContext {
                key_a,
                key_b,
                output_key,
                and,
            } => utility::combine_boolean_context((*key_a, *key_b), *output_key, *and, st),
            Step::RecordTarget {
                input_key,
                output_list_key,
            } => utility::record_target(*input_key, *output_list_key, st),
            Step::MultiSelect(m) => m.resolve(base, game, st),
            Step::PushUnit {
                target_key,
                distance_key,
                distance,
                collision_key,
                source_key,
                ignore_obstacles,
            } => crate::engine::steps::movement::push_unit(
                *target_key,
                *distance_key,
                *distance,
                *collision_key,
                *source_key,
                *ignore_obstacles,
                base.optional,
                game,
                st,
            ),
            Step::MoveTowardTarget {
                target_hex_key,
                unit,
            } => movement::move_toward_target(*target_hex_key, *unit, game, st),
            Step::SwapUnits { unit_a, unit_b } => crate::engine::steps::movement::swap_units(
                *unit_a,
                *unit_b,
                base.optional,
                game,
                st,
            ),
            Step::ForceDiscard {
                victim_key,
                immunity_source,
            } => cards::force_discard(*victim_key, *immunity_source, game, st),
            Step::ForceDiscardOrDefeat {
                victim_key,
                immunity_source,
            } => cards::force_discard_or_defeat(*victim_key, *immunity_source, game, st),
            Step::ForceDiscardKind { victim_key, basic } => {
                cards::force_discard_kind(*victim_key, *basic, game, st)
            }
            Step::ForceDiscardByColor {
                victim_key,
                color,
                color_key,
                output_key,
            } => cards::force_discard_by_color(
                *victim_key,
                *color,
                *color_key,
                *output_key,
                game,
                st,
            ),
            Step::SwapCard {
                target,
                source_key,
                hero_key,
            } => cards::swap_card(*target, *source_key, *hero_key, game, st),
            Step::SwapWithDeckCard {
                hero,
                outgoing,
                incoming_key,
                facedown_if_from_discard_or_resolved,
            } => cards::swap_with_deck_card(
                *hero,
                *outgoing,
                *incoming_key,
                *facedown_if_from_discard_or_resolved,
                game,
                st,
            ),
            Step::StealCoins {
                victim_key,
                amount,
                amount_key,
                output_key,
            } => cards::steal_coins(*victim_key, *amount, *amount_key, *output_key, st),
            Step::ChooseCardColor {
                output_key,
                player_key,
                prompt,
            } => selection::choose_card_color(*output_key, *player_key, prompt, base, st),
            Step::GuessCardColor(g) => g.resolve(base, game, st),
            Step::RevealAndResolveGuess(r) => r.resolve(game, st),
            Step::ValidateRepeat {
                and_with_key,
                output_key,
            } => utility::validate_repeat(*and_with_key, *output_key, game, st),
            Step::CountCards {
                hero,
                card_container,
                output_key,
            } => cards::count_cards(*hero, *card_container, *output_key, game, st),
            Step::GainCoins { hero_key, amount } => {
                crate::engine::steps::cards::gain_coins(*hero_key, *amount, st)
            }
            Step::GainItem {
                hero_key,
                stat,
                amount,
            } => cards::gain_item(*hero_key, *stat, *amount, st),
            Step::CheckSoloWin {
                hero_key,
                threshold,
            } => cards::check_solo_win(*hero_key, *threshold, st),
            Step::OfferPassive(offer) => offer.resolve(base, game, st),
            Step::MarkPassiveUsed { card, provider } => {
                crate::engine::steps::passives::mark_passive_used(*card, *provider, game, st)
            }
            Step::CreateEffect(s) => s.resolve(game, st),
            Step::ScheduleJourneyReturn {
                enemy_key,
                move_after,
                card,
            } => crate::engine::active::schedule_journey_return(
                *enemy_key,
                *move_after,
                *card,
                game,
                st,
            ),
            Step::ScheduleActionControl { hero_key } => {
                crate::engine::active::schedule_action_control(*hero_key, game, st)
            }
            Step::SetCardInitiative { hero_key, value } => {
                cards::set_card_initiative(*hero_key, *value, game, st)
            }
            Step::RestoreCardInitiative { card, original } => {
                cards::restore_card_initiative(*card, *original, game, st)
            }
            Step::CheckMinionProtection {
                minion,
                killer,
                tried,
            } => crate::engine::combat::check_minion_protection(
                *minion, *killer, tried, base, game, st,
            ),
            Step::ResolveTurnStartHex {
                unit_key,
                output_key,
            } => movement::resolve_turn_start_hex(*unit_key, *output_key, base.optional, game, st),
            Step::RetrieveUnresolvedCard { hero } => {
                cards::retrieve_unresolved_card(*hero, base, game, st)
            }
            Step::RetrieveCard { card_key, hero_key } => {
                cards::retrieve_card(*card_key, *hero_key, st)
            }
            Step::RetrieveAllDiscarded { hero_key } => cards::retrieve_all_discarded(*hero_key, st),
            Step::SwapItemCard {
                hero_key,
                item_card_key,
                target_card_key,
            } => cards::swap_item_card(*hero_key, *item_card_key, *target_card_key, game, st),
            Step::ConvertCardToItem { card_key, hero } => {
                cards::convert_card_to_item(*card_key, *hero, st, game)
            }
            Step::ApplyAfterAttackCardText { hero } => {
                cards::apply_after_attack_card_text(*hero, game, st)
            }
            Step::SnapshotAdjacentHeroes {
                target_key,
                output_key,
            } => {
                crate::engine::combat::snapshot_adjacent_heroes(*target_key, *output_key, game, st)
            }
            Step::PlaceRunes { hero, placed } => runes::place_runes(*hero, placed, base, st),
            Step::ChooseRune(c) => c.resolve(base, st),
            Step::PerformPrimaryAction {
                card_key,
                hero,
                exclude_target_key,
            } => {
                cards::perform_primary_action(*card_key, *hero, *exclude_target_key, base, game, st)
            }
            Step::ForceDefenseCardMovement { defender_key } => {
                cards::force_defense_card_movement(*defender_key, game, st)
            }
            Step::PerformCardAction(p) => p.resolve(base, game, st),
            Step::CastSpell(c) => c.resolve(base, game, st),
            Step::WishSequence {
                caster,
                started,
                required,
                perform_wish_action,
            } => spells::wish_sequence(*caster, started, *required, *perform_wish_action, game, st),
            Step::PrepareSpellbook => spells::prepare_spellbook(game, st),
            Step::RemovePreparedSpells {
                caster,
                max,
                removed,
            } => spells::remove_prepared_spells(*caster, *max, removed, base, game, st),
            Step::RestoreSpentLifeCounter { hero, amount } => {
                crate::engine::combat::restore_spent_life_counter(*hero, *amount, game, st)
            }
            Step::SwapResolvedCards {
                hero_key,
                card_a_key,
                card_b_key,
            } => cards::swap_resolved_cards(*hero_key, *card_a_key, *card_b_key, st),
            Step::Laugh { output_key } => passives::laugh(*output_key, base, game, st),
            Step::RestoreActionContext { .. } => {
                st.ctx.restore_action_context();
                StepResult::done()
            }
            Step::PlaceMarker {
                marker,
                target,
                value,
            } => crate::engine::steps::markers::place_marker(*marker, *target, *value, st),
            Step::RemoveMarker { marker } => {
                crate::engine::steps::markers::remove_marker(*marker, st)
            }
            Step::CoDirectionalDrag {
                keys,
                ignore_path_obstacles,
                anchor_is_token,
            } => crate::engine::steps::movement::co_directional_drag(
                *keys,
                *ignore_path_obstacles,
                *anchor_is_token,
                game,
                st,
            ),
            Step::EndPhase => crate::engine::end_phase::end_phase(st),
            Step::MinionBattle => crate::engine::end_phase::minion_battle(game, st),
            Step::ChooseMinionRemoval {
                losing_team,
                remaining_to_remove,
                zone,
            } => crate::engine::end_phase::choose_minion_removal(
                *losing_team,
                *remaining_to_remove,
                *zone,
                base,
                game,
                st,
            ),
            Step::LanePush {
                lane,
                losing_team,
                target_zone,
                skip_wave_counter,
            } => crate::engine::end_phase::lane_push(
                *lane,
                *losing_team,
                *target_zone,
                *skip_wave_counter,
                game,
                st,
            ),
            Step::EndPhaseCleanup => crate::engine::end_phase::end_phase_cleanup(game, st),
            Step::ResolveUpgrades => crate::engine::end_phase::resolve_upgrades(base, game, st),
            Step::RoundReset => crate::engine::end_phase::round_reset(st),
            Step::ResolveDisplacement { displacements } => {
                crate::engine::end_phase::resolve_displacement(displacements, base, game, st)
            }
            Step::PlaceUnit {
                unit,
                destination_key,
                target_hex,
            } => crate::engine::end_phase::place_unit(
                *unit,
                *destination_key,
                *target_hex,
                base,
                game,
                st,
            ),
            Step::PlaceToken(p) => p.resolve(game, st),
            Step::PlaceTokenTrail(p) => p.resolve(st),
            Step::PlaceTokenBatch(p) => p.resolve(base.optional, game, st),
            Step::PlaceTokensInLine(p) => p.resolve(game, st),
            Step::OfferRockUltimate(o) => o.resolve(game, st),
            Step::RemoveToken { token } => markers::remove_token(*token, game, st),
            Step::PlaceTurret {
                hex_key,
                owner,
                output_key,
            } => markers::place_turret(*hex_key, *owner, *output_key, base.optional, game, st),
            Step::RemoveTurret { output_key } => {
                markers::remove_turret(*output_key, base.optional, game, st)
            }
            Step::MoveToken(m) => m.resolve(game, st),
        }
    }
}
