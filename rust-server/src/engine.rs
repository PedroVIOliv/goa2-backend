//! O interpretador da pilha de passos.
//!
//! Referência: `goa2/engine/handler.py`, `goa2/engine/steps/base.py`, `goa2/domain/input.py`.
//! Como no Python: o passo do topo sai da pilha e roda; se pedir decisão, volta para a pilha
//! e a partida para; a resposta é gravada no próprio passo, que roda de novo do começo.

use crate::board::{Hex, Team};
use crate::context::{Ctx, Key, Val};
use crate::data::Action;
use crate::error::InputError;
use crate::state::{CardId, EntityId, Game, State};
use crate::steps::Step;

/// Trecho da referência que o Rust ainda não tem: um marcador de desenvolvimento, como o
/// `todo!()`. A conferência para aqui, com o nome, em vez de seguir com um palpite. Um herói só
/// é oferecido para jogar com a conferência completa (`effects::hero_is_ready`), então nenhum
/// caminho de herói disponível chega aqui (`docs/construcao.md`).
#[macro_export]
macro_rules! not_ported {
    ($($arg:tt)*) => { panic!("não portado: {}", format!($($arg)*)) };
}

/// As respostas de texto fixo do Python.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Choice {
    Confirm,
    Yes,
    No,
    Skip,
    Pass,
    Respawn,
}

impl Choice {
    /// O texto que o Python (e o frontend) usa.
    pub fn as_str(self) -> &'static str {
        match self {
            Choice::Confirm => "CONFIRM",
            Choice::Yes => "YES",
            Choice::No => "NO",
            Choice::Skip => "SKIP",
            Choice::Pass => "PASS",
            Choice::Respawn => "RESPAWN",
        }
    }
}

/// Uma resposta (ou opção) de jogador: o `selection_value` do Python, com tipo.
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum Sel {
    Action(Action),
    Entity(EntityId),
    Card(CardId),
    Hex(Hex),
    Int(i64),
    Choice(Choice),
}

/// `InputRequestType` da referência.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ReqKind {
    ChooseAction,
    ChooseActor,
    SelectUnit,
    SelectHex,
    SelectCard,
    SelectCardOrPass,
    SelectNumber,
    SelectOption,
    SelectUnitOrToken,
    ConfirmPassive,
    ChooseRespawn,
    ChooseRespawnHex,
    UpgradePhase,
}

impl ReqKind {
    /// Os tipos de resposta que algum passo lê neste pedido. Resposta de outro tipo o motor não
    /// tem como interpretar. A lista é a união do que os passos do Python leem: a casa responde
    /// direto ao `CHOOSE_RESPAWN`, o deslocamento aceita lacaio ou casa, "SKIP" e "PASS" valem
    /// onde há o que pular.
    pub fn reads(self, answer: &Sel) -> bool {
        use ReqKind::*;
        match answer {
            Sel::Action(_) => self == ChooseAction,
            Sel::Entity(_) => matches!(
                self,
                ChooseActor | SelectUnit | SelectUnitOrToken | SelectHex
            ),
            Sel::Hex(_) => matches!(
                self,
                SelectHex | SelectUnit | ChooseRespawn | ChooseRespawnHex
            ),
            Sel::Card(_) => matches!(self, SelectCard | SelectCardOrPass | UpgradePhase),
            Sel::Int(_) => self == SelectNumber,
            Sel::Choice(_) => !matches!(self, ChooseActor | UpgradePhase),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            ReqKind::ChooseAction => "CHOOSE_ACTION",
            ReqKind::ChooseActor => "CHOOSE_ACTOR",
            ReqKind::SelectUnit => "SELECT_UNIT",
            ReqKind::SelectHex => "SELECT_HEX",
            ReqKind::SelectCard => "SELECT_CARD",
            ReqKind::SelectCardOrPass => "SELECT_CARD_OR_PASS",
            ReqKind::SelectNumber => "SELECT_NUMBER",
            ReqKind::SelectOption => "SELECT_OPTION",
            ReqKind::SelectUnitOrToken => "SELECT_UNIT_OR_TOKEN",
            ReqKind::ConfirmPassive => "CONFIRM_PASSIVE",
            ReqKind::ChooseRespawn => "CHOOSE_RESPAWN",
            ReqKind::ChooseRespawnHex => "CHOOSE_RESPAWN_HEX",
            ReqKind::UpgradePhase => "UPGRADE_PHASE",
        }
    }
}

/// Quem responde: um herói (índice em `Game::heroes`) ou um time ("team:RED").
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Player {
    Hero(u8),
    Team(Team),
    /// `player_id="simultaneous"`: todos respondem (fase de upgrade).
    Simultaneous,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub kind: ReqKind,
    pub player: Player,
    pub options: Vec<Sel>,
    pub can_skip: bool,
}

impl Request {
    pub fn new(kind: ReqKind, player: Player, options: Vec<Sel>) -> Request {
        Request {
            kind,
            player,
            options,
            can_skip: false,
        }
    }

    /// A resposta está entre as opções oferecidas (ou é "SKIP" num pedido que deixa pular).
    pub fn offers(&self, answer: &Sel) -> bool {
        self.options.contains(answer) || (self.can_skip && *answer == Sel::Choice(Choice::Skip))
    }
}

/// De que unidade um passo fala: o par `unit_id`/`unit_key` do Python num tipo só.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub enum UnitRef {
    /// Quem age (`current_actor_id`): o padrão do Python, sem `unit_id` nem `unit_key`.
    #[default]
    Actor,
    /// `unit_id`: esta unidade.
    Id(EntityId),
    /// `unit_key`: a unidade guardada no contexto; sem ela, quem age.
    Key(Key),
}

impl UnitRef {
    pub fn resolve(self, st: &State) -> Option<EntityId> {
        match self {
            UnitRef::Actor => st.current_actor,
            UnitRef::Id(e) => Some(e),
            UnitRef::Key(k) => st.ctx.entity(k).or(st.current_actor),
        }
    }
}

/// De que herói um passo fala: o par `hero_id`/`hero_key` do Python.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum HeroRef {
    /// `hero_id`: o índice em `Game::heroes`.
    Id(u8),
    /// `hero_key`: o herói guardado no contexto (nada, se a unidade não for herói).
    Key(Key),
}

impl HeroRef {
    pub fn resolve(self, st: &State) -> Option<u8> {
        match self {
            HeroRef::Id(h) => Some(h),
            HeroRef::Key(k) => st.ctx.entity(k).and_then(|e| st.hero_of(e)),
        }
    }
}

/// De que carta um passo fala: o par `card_id`/`card_key` do Python.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum CardRef {
    Id(CardId),
    Key(Key),
}

impl CardRef {
    pub fn resolve(self, st: &State) -> Option<CardId> {
        match self {
            CardRef::Id(c) => Some(c),
            CardRef::Key(k) => match st.ctx.some(k) {
                Some(Val::Card(c)) => Some(*c),
                _ => None,
            },
        }
    }
}

/// Os campos de `GameStep` que todo passo tem.
#[derive(Clone, Debug, Default)]
pub struct Base {
    pub pending: Option<Sel>,
    pub optional: bool,
    pub active_if: Option<Key>,
    pub skip_if: Option<Key>,
}

#[derive(Clone, Debug)]
pub struct Frame {
    pub base: Base,
    pub step: Step,
}

impl Frame {
    pub fn should_skip(&self, ctx: &Ctx) -> bool {
        if let Some(k) = self.base.active_if
            && !ctx.truthy(k)
        {
            return true;
        }
        if let Some(k) = self.base.skip_if {
            // `context.get(k) is not None`: a chave com `None` não pula.
            if ctx.some(k).is_some() {
                return true;
            }
        }
        false
    }
}

/// Todo passo vira um `Frame` com os campos de `GameStep` no padrão (obrigatório, sem guarda).
impl<T: Into<Step>> From<T> for Frame {
    fn from(step: T) -> Frame {
        Frame {
            base: Base::default(),
            step: step.into(),
        }
    }
}

#[derive(Debug, Default)]
pub struct StepResult {
    pub unfinished: bool,
    pub request: Option<Request>,
    pub new_steps: Vec<Frame>,
    pub abort: bool,
    /// Houve evento público (o ensaio para no primeiro).
    pub event: bool,
}

impl StepResult {
    pub fn done() -> StepResult {
        StepResult::default()
    }
    pub fn then(new_steps: Vec<Frame>) -> StepResult {
        StepResult {
            new_steps,
            ..Default::default()
        }
    }
    pub fn ask(request: Request) -> StepResult {
        StepResult {
            request: Some(request),
            ..Default::default()
        }
    }
    /// Terminou e houve evento público.
    pub fn event() -> StepResult {
        StepResult {
            event: true,
            ..Default::default()
        }
    }
    /// Aborta a ação se `mandatory` (o passo era obrigatório); senão só termina.
    pub fn abort_if(mandatory: bool) -> StepResult {
        StepResult {
            abort: mandatory,
            ..Default::default()
        }
    }
    pub fn abort() -> StepResult {
        StepResult {
            abort: true,
            ..Default::default()
        }
    }
}

/// `push_steps`: o primeiro da lista fica no topo.
pub fn push_steps(st: &mut State, steps: Vec<Frame>) {
    st.stack.extend(steps.into_iter().rev());
}

/// Recusar a resposta do tipo certo que não estava entre as opções oferecidas. Desligado: o
/// servidor Python aceita e cada passo decide o que faz com ela (em geral pede de novo), e o
/// Rust segue igual até a decisão do ticket `.scratch/motor-rust/issues/10-respostas-fora-da-oferta.md`.
pub const REJECT_ANSWERS_OUTSIDE_THE_OFFER: bool = false;

/// `submit_input`: grava a resposta no passo do topo. `Err` só para o que o motor não consegue
/// interpretar (sem pedido em aberto, tipo de resposta que o pedido não lê, id que não existe);
/// o estado não muda.
pub fn submit_input(st: &mut State, answer: Sel) -> Result<(), InputError> {
    let (Some(request), Some(top)) = (&st.request, st.stack.last_mut()) else {
        return Err(InputError::NoPendingRequest);
    };
    if !request.kind.reads(&answer) {
        return Err(InputError::WrongKind {
            request: request.kind,
            answer,
        });
    }
    match answer {
        Sel::Entity(e) if e as usize >= st.entities.len() => {
            return Err(InputError::UnknownEntity(e));
        }
        Sel::Card(c) if c as usize >= st.cards.len() => return Err(InputError::UnknownCard(c)),
        _ => {}
    }
    if REJECT_ANSWERS_OUTSIDE_THE_OFFER && !request.offers(&answer) {
        return Err(InputError::NotOffered(answer));
    }
    top.base.pending = Some(answer);
    st.request = None;
    Ok(())
}

/// `process_stack`: roda a pilha até pedir decisão ou esvaziar.
pub fn process_stack(game: &Game, st: &mut State) {
    if st.phase == crate::state::Phase::GameOver {
        return;
    }
    let mut count = 0;
    while let Some(mut frame) = st.stack.pop() {
        count += 1;
        assert!(count <= 1000, "laço infinito na pilha de passos");
        if frame.should_skip(&st.ctx) {
            continue;
        }
        let result = frame.step.resolve(&mut frame.base, game, st);
        if result.abort {
            clear_after_abort(st);
            continue;
        }
        if let Some(mut request) = result.request {
            if let Some(controller) = action_controller(st, request.player) {
                request.player = controller;
            }
            let confirm_only = matches!(frame.step, Step::ConfirmResolution { .. });
            st.stack.push(frame);
            manage_rollback(st, &request, confirm_only);
            st.request = Some(request);
            return;
        }
        if result.unfinished {
            st.stack.push(frame);
        }
        st.stack.extend(result.new_steps.into_iter().rev());
    }
}

/// `_clear_after_abort`: descarta o resto da ação até a fronteira do turno.
fn clear_after_abort(st: &mut State) {
    if st.ctx.truthy(Key::DefenseCardId) && st.ctx.truthy(Key::IsPrimaryDefense) {
        not_ported!("abortar durante a defesa (_clear_to_pending_combat)");
    }
    while let Some(top) = st.stack.last() {
        if top.step.is_abort_boundary() {
            break;
        }
        if top.step.is_restore_action_context() {
            not_ported!("abortar com ação aninhada (RestoreActionContextStep)");
        }
        st.stack.pop();
    }
    if st.ctx.get(Key::ActionContextStack).is_some() {
        not_ported!("abortar com pilha de contextos de ação");
    }
    st.ctx.remove(Key::RepeatedAction);
}

/// A parte de `GameSession._manage_rollback` (`engine/session.py`) que muda o jogo: um pedido a
/// outro jogador no turno de alguém é fronteira (`rollback_reanchor_pending`), e então o
/// `ConfirmResolutionStep` do dono se completa sozinho; um pedido de ação do dono (que não seja
/// só confirmar) desfaz a marca. As fotos para desfazer não importam ao motor.
fn manage_rollback(st: &mut State, request: &Request, confirm_only: bool) {
    let Some(actor) = st.current_actor else {
        return;
    };
    if st.ctx.truthy(Key::RollbackFrozen) {
        return;
    }
    let owner = st.resolution_owner.map_or(actor, |h| st.hero_entity(h));
    if !matches!(request.player, Player::Hero(h) if st.hero_entity(h) == owner) {
        st.ctx.set(Key::RollbackReanchorPending, Val::Bool(true));
    } else if !confirm_only {
        st.ctx.remove(Key::RollbackReanchorPending);
    }
}

/// `_action_controller` (The Ultimate Trick, Hanu): só muda quem responde.
fn action_controller(st: &State, _player: Player) -> Option<Player> {
    if crate::active::has_type(st, crate::active::EffectType::ControlNextAction) {
        not_ported!("controle de ação (CONTROL_NEXT_ACTION)");
    }
    None
}
