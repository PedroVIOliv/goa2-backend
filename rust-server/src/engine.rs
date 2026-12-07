//! O interpretador da pilha de passos.
//!
//! Referência: `goa2/engine/handler.py`, `goa2/engine/steps/base.py`, `goa2/domain/input.py`.
//! Como no Python: o passo do topo sai da pilha e roda; se pedir decisão, volta para a pilha
//! e a partida para; a resposta é gravada no próprio passo, que roda de novo do começo.

use crate::board::{Hex, Team};
use crate::data::Action;
use crate::state::{CardId, EntityId, Game, State};
use crate::steps::Step;

/// Trecho da referência que o Rust ainda não tem. A conferência para aqui, com o nome,
/// em vez de seguir com um palpite.
#[macro_export]
macro_rules! not_ported {
    ($($arg:tt)*) => { panic!("não portado: {}", format!($($arg)*)) };
}

pub type Key = &'static str;

/// Um valor do contexto de execução (`state.execution_context` do Python).
#[derive(Clone, Debug, PartialEq)]
pub enum Val {
    /// A chave existe com `None` (o Python distingue de chave ausente em `in` e `pop`).
    None,
    Bool(bool),
    Int(i64),
    Str(&'static str),
    Entity(EntityId),
    Card(CardId),
    Hex(Hex),
    Action(Action),
    List(Vec<Val>),
}

impl Val {
    /// Verdade do Python: `None`, falso, 0, texto vazio e lista vazia são falsos.
    pub fn truthy(&self) -> bool {
        match self {
            Val::None => false,
            Val::Bool(b) => *b,
            Val::Int(n) => *n != 0,
            Val::Str(s) => !s.is_empty(),
            Val::List(v) => !v.is_empty(),
            _ => true,
        }
    }

    pub fn entity(&self) -> Option<EntityId> {
        match self {
            Val::Entity(e) => Some(*e),
            Val::None => None,
            v => panic!("esperava entidade, veio {v:?}"),
        }
    }

    pub fn int(&self) -> Option<i64> {
        match self {
            Val::Int(n) => Some(*n),
            Val::None => None,
            v => panic!("esperava número, veio {v:?}"),
        }
    }
}

impl Ctx {
    /// `context.get(k)` que não seja `None`.
    pub fn some(&self, k: &str) -> Option<&Val> {
        self.get(k).filter(|v| **v != Val::None)
    }

    pub fn entity(&self, k: &str) -> Option<EntityId> {
        self.some(k).and_then(Val::entity)
    }
}

/// O contexto de execução: um dicionário pequeno de chaves fixas no código.
#[derive(Clone, Debug, Default)]
pub struct Ctx(Vec<(Key, Val)>);

impl Ctx {
    pub fn get(&self, k: &str) -> Option<&Val> {
        self.0.iter().find(|(key, _)| *key == k).map(|(_, v)| v)
    }
    pub fn set(&mut self, k: Key, v: Val) {
        match self.0.iter_mut().find(|(key, _)| *key == k) {
            Some(slot) => slot.1 = v,
            None => self.0.push((k, v)),
        }
    }
    pub fn remove(&mut self, k: &str) -> Option<Val> {
        let i = self.0.iter().position(|(key, _)| *key == k)?;
        Some(self.0.remove(i).1)
    }
    pub fn clear(&mut self) {
        self.0.clear();
    }
    pub fn truthy(&self, k: &str) -> bool {
        self.get(k).is_some_and(Val::truthy)
    }
}

/// Uma resposta (ou opção) de jogador: o `selection_value` do Python, com tipo.
#[derive(Clone, Debug, PartialEq)]
pub enum Sel {
    Action(Action),
    Entity(EntityId),
    Card(CardId),
    Hex(Hex),
    Int(i64),
    /// Opções de texto fixo: "CONFIRM", "YES", "SKIP"...
    Tag(&'static str),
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

impl From<Step> for Frame {
    fn from(step: Step) -> Frame {
        Frame {
            base: Base::default(),
            step,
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

/// `submit_input`: grava a resposta no passo do topo.
pub fn submit_input(st: &mut State, answer: Sel) {
    let top = st
        .stack
        .last_mut()
        .expect("nenhum passo esperando resposta");
    top.base.pending = Some(answer);
    st.request = None;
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
    if st.ctx.truthy("defense_card_id") && st.ctx.truthy("is_primary_defense") {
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
    if st.ctx.get("action_context_stack").is_some() {
        not_ported!("abortar com pilha de contextos de ação");
    }
    st.ctx.remove("repeated_action");
}

/// A parte de `GameSession._manage_rollback` (`engine/session.py`) que muda o jogo: um pedido a
/// outro jogador no turno de alguém é fronteira (`rollback_reanchor_pending`), e então o
/// `ConfirmResolutionStep` do dono se completa sozinho; um pedido de ação do dono (que não seja
/// só confirmar) desfaz a marca. As fotos para desfazer não importam ao motor.
fn manage_rollback(st: &mut State, request: &Request, confirm_only: bool) {
    let Some(actor) = st.current_actor else {
        return;
    };
    if st.ctx.truthy("rollback_frozen") {
        return;
    }
    let owner = st.resolution_owner.map_or(actor, |h| st.hero_entity(h));
    if !matches!(request.player, Player::Hero(h) if st.hero_entity(h) == owner) {
        st.ctx.set("rollback_reanchor_pending", Val::Bool(true));
    } else if !confirm_only {
        st.ctx.remove("rollback_reanchor_pending");
    }
}

/// `_action_controller` (The Ultimate Trick, Hanu): só muda quem responde.
fn action_controller(st: &State, _player: Player) -> Option<Player> {
    if crate::active::has_type(st, crate::active::EffectType::ControlNextAction) {
        not_ported!("controle de ação (CONTROL_NEXT_ACTION)");
    }
    None
}
