//! O interpretador da pilha de passos.
//!
//! Referência: `goa2/engine/handler.py`, `goa2/engine/steps/base.py`, `goa2/domain/input.py`.
//! Como no Python: o passo do topo sai da pilha e roda; se pedir decisão, volta para a pilha
//! e a partida para; a resposta é gravada no próprio passo, que roda de novo do começo.

pub mod active;
pub mod clock;
pub mod combat;
pub mod context;
pub mod end_phase;
pub mod filters;
pub mod overrides;
pub mod phases;
pub mod probe;
pub mod replay;
pub mod rules;
pub mod session;
pub mod snapshot;
pub mod starting_positions;
pub mod steps;
pub mod topology;

use crate::data::Action;
use crate::domain::board::{Hex, Team};
use crate::domain::state::{CardId, EntityId, Game, State};
use crate::domain::wire::{Meta, Prompt, V};
use crate::engine::active::{EffectType, has_type};
use crate::engine::context::{Ctx, Key, Val};
use crate::engine::steps::Step;
use crate::error::InputError;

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
    /// Terminar uma seleção de vários (`MultiSelectStep`).
    Done,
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
            Choice::Done => "DONE",
        }
    }

    /// O texto que o Python mostra na opção quando o passo não diz outro (`InputOption.text`).
    pub fn text(self) -> &'static str {
        match self {
            Choice::Confirm => "Confirm",
            Choice::Yes => "Yes",
            Choice::No => "No",
            c => c.as_str(),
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
    /// Uma cor de carta nomeada (`SELECT_OPTION` de `ChooseCardColorStep` e `GuessCardColorStep`,
    /// onde o `id` da opção é o nome da cor).
    Color(crate::data::Color),
    /// Uma runa (`SELECT_OPTION` de `ChooseRuneStep` e `PlaceRunesStep`, onde o `id` da opção é
    /// o valor da runa e o texto é o valor com a primeira letra maiúscula).
    Rune(crate::data::Rune),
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
                ChooseActor | SelectUnit | SelectUnitOrToken | SelectHex | SelectOption
            ),
            Sel::Hex(_) => matches!(
                self,
                SelectHex | SelectUnit | ChooseRespawn | ChooseRespawnHex
            ),
            Sel::Card(_) => matches!(self, SelectCard | SelectCardOrPass | UpgradePhase),
            Sel::Int(_) => matches!(self, SelectNumber | SelectOption),
            Sel::Choice(_) => !matches!(self, ChooseActor | UpgradePhase),
            Sel::Color(_) | Sel::Rune(_) => self == SelectOption,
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

/// O texto e os números de uma opção (`InputOption.text` e `.metadata`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct OptionInfo {
    pub text: Prompt,
    /// Até dois pares (chave do Python, valor), na ordem do Python.
    pub metadata: [Option<(&'static str, V)>; 2],
}

impl OptionInfo {
    pub fn new(text: impl Into<Prompt>) -> OptionInfo {
        OptionInfo {
            text: text.into(),
            metadata: [None; 2],
        }
    }

    /// Uma chave de `metadata` (no máximo duas).
    pub fn meta(mut self, key: &'static str, value: impl Into<V>) -> OptionInfo {
        let free = self.metadata.iter_mut().find(|m| m.is_none());
        *free.expect("OptionInfo com mais de dois metadados") = Some((key, value.into()));
        self
    }
}

/// `InputRequest` (`domain/input.py`). `wire::request_json` dá o JSON que o frontend recebe.
#[derive(Clone, Debug)]
pub struct Request {
    pub kind: ReqKind,
    pub player: Player,
    /// O texto do pedido. O frontend reconhece alguns pedidos por ele.
    pub prompt: Prompt,
    /// As opções, na ordem do Python (o bot desempata pela primeira).
    pub options: Vec<Sel>,
    pub can_skip: bool,
    /// `can_rollback`: quem responde pode desfazer até a âncora. Só a sessão do jogo ao vivo liga
    /// (`session.rs`); sem ela fica sempre falso.
    pub can_rollback: bool,
    /// O texto e os números de cada opção, na ordem de `options`. Vazio quando o texto de cada
    /// opção é o padrão (o id; "Yes", "No" e "Confirm" nas respostas fixas) e com a partida fora
    /// do ar (`Request::live`).
    pub option_info: Vec<OptionInfo>,
    /// `context`: as chaves a mais que o Python manda no pedido (valor do ataque, defesa
    /// necessária...), com o nome do Python. Vazio com a partida fora do ar.
    pub context: Vec<(&'static str, Meta)>,
    /// O herói a quem o pedido era dirigido, quando o Hanu o responde por ele (The Ultimate
    /// Trick): o `context["controlled_hero_id"]` do Python, que existe também fora do jogo ao
    /// vivo porque o desfazer o lê.
    pub controlled: Option<u8>,
}

impl Request {
    /// Na ordem do Python: `request_type`, `player_id`, `prompt`, `options`.
    pub fn new(
        kind: ReqKind,
        player: Player,
        prompt: impl Into<Prompt>,
        options: Vec<Sel>,
    ) -> Request {
        Request {
            kind,
            player,
            prompt: prompt.into(),
            options,
            can_skip: false,
            can_rollback: false,
            option_info: Vec::new(),
            context: Vec::new(),
            controlled: None,
        }
    }

    /// `can_skip=True`.
    pub fn skippable(mut self, can_skip: bool) -> Request {
        self.can_skip = can_skip;
        self
    }

    /// O que só quem mostra ou pontua o pedido usa (`info` e `context`): `fill` só roda com os
    /// números ligados (`State::numbers`: a partida ao vivo, ou `Events::numbers_only`), e o
    /// treino e a busca não pagam por isso.
    #[inline]
    pub fn live(self, st: &State, fill: impl FnOnce(Request) -> Request) -> Request {
        /// Fora de linha e fria, como `State::collect`.
        #[cold]
        #[inline(never)]
        fn filled(r: Request, fill: impl FnOnce(Request) -> Request) -> Request {
            fill(r)
        }
        if st.numbers() {
            filled(self, fill)
        } else {
            self
        }
    }

    /// O texto e os números de cada opção, na ordem de `options`. Dentro de `live`.
    pub fn info(mut self, info: impl IntoIterator<Item = OptionInfo>) -> Request {
        self.option_info = info.into_iter().collect();
        self
    }

    /// Uma chave de `context`. Dentro de `live`.
    pub fn context(mut self, key: &'static str, value: impl Into<Meta>) -> Request {
        self.context.push((key, value.into()));
        self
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

    /// Para os passos em que a falta da unidade não cai em quem age (`DefeatUnitStep`,
    /// `CheckUnitTypeStep`, `CheckDistanceStep`...): só o `x_id` ou o valor de `x_key`.
    pub fn given(self, st: &State) -> Option<EntityId> {
        match self {
            UnitRef::Actor => None,
            UnitRef::Id(e) => Some(e),
            UnitRef::Key(k) => st.ctx.entity(k),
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
    /// O passo pediu uma decisão: o pedido está em `State::request` (`State::ask`).
    pub asked: bool,
    pub new_steps: Vec<Frame>,
    pub abort: bool,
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

impl State {
    /// Pede uma decisão (o `requires_input=True, input_request=...` do Python): o pedido fica
    /// em aberto no estado e o passo volta para a pilha. O pedido vai direto para o estado, e
    /// não dentro do `StepResult`, porque todo passo devolve um `StepResult` e quase nenhum pede
    /// decisão: com o pedido dentro, o resultado teria 160 bytes em vez de 32.
    pub fn ask(&mut self, request: Request) -> StepResult {
        self.request = Some(request);
        StepResult {
            asked: true,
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
    run_stack::<false, false>(game, st, &mut |_, _| false);
}

/// `process_stack` para a sessão do jogo ao vivo: diz se a marca de fronteira
/// (`rollback_reanchor_pending`) estava de pé quando o pedido em aberto foi feito, antes de
/// `manage_rollback` apagá-la. É o que a sessão precisa para saber se a foto de desfazer ficou
/// antes de uma fronteira (mina disparada, palpite revelado). O treino chama `process_stack`.
pub fn process_stack_anchored(game: &Game, st: &mut State) -> bool {
    run_stack::<true, false>(game, st, &mut |_, _| false)
}

/// Por que `process_stack_until` voltou.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Halt {
    /// Um passo pediu decisão: o pedido está em `State::request`.
    Asked,
    /// A pilha esvaziou, ou a partida já tinha acabado.
    Empty,
    /// `stop` disse sim para o passo do topo, que continua na pilha, intacto.
    Stopped,
}

/// `process_stack(stop_before_step=...)`: roda a pilha como `process_stack`, mas antes de cada
/// passo pergunta a `stop` (com o estado e o passo do topo, que ainda não saiu da pilha); se a
/// resposta é sim, para ali. O passo fica no topo: para seguir, chame `process_stack` (ou esta
/// função com outra condição; com a mesma, o passo do topo para de novo na hora). Como no Python,
/// a pergunta vem antes de a regra de pular o passo ser olhada. A condição é um parâmetro de tipo,
/// então `process_stack` e `process_stack_anchored`, que não têm condição, não pagam nada por ela.
pub fn process_stack_until(
    game: &Game,
    st: &mut State,
    mut stop: impl FnMut(&State, &Frame) -> bool,
) -> Halt {
    let mut stopped = false;
    run_stack::<false, true>(game, st, &mut |st, top| {
        stopped = stop(st, top);
        stopped
    });
    if stopped {
        Halt::Stopped
    } else if st.request.is_some() {
        Halt::Asked
    } else {
        Halt::Empty
    }
}

/// `STOPPING` liga a pergunta a `stop` antes de cada passo; com `false` o laço é o de sempre, sem
/// o `stop` (a condição de `process_stack` é um fecho que não faz nada e some na compilação).
fn run_stack<const ANCHORED: bool, const STOPPING: bool>(
    game: &Game,
    st: &mut State,
    stop: &mut impl FnMut(&State, &Frame) -> bool,
) -> bool {
    if st.phase == crate::domain::state::Phase::GameOver {
        return false;
    }
    let mut count = 0;
    loop {
        if STOPPING && st.stack.last().is_some_and(|top| stop(st, top)) {
            return false;
        }
        let Some(mut frame) = st.stack.pop() else {
            break;
        };
        count += 1;
        assert!(count <= 1000, "laço infinito na pilha de passos");
        if frame.should_skip(&st.ctx) {
            frame.step.on_skip(st);
            continue;
        }
        let result = frame.step.resolve(&mut frame.base, game, st);
        if result.abort {
            clear_after_abort(st);
            continue;
        }
        if result.asked {
            let player = st.request.as_ref().expect("pediu sem pedido").player;
            if has_type(st, EffectType::ControlNextAction) {
                remap_to_controller(st, player);
            }
            let confirm_only = matches!(frame.step, Step::ConfirmResolution { .. });
            st.stack.push(frame);
            let boundary = ANCHORED && st.ctx.truthy(Key::RollbackReanchorPending);
            manage_rollback(st, player, confirm_only);
            return boundary;
        }
        if result.unfinished {
            st.stack.push(frame);
        }
        st.stack.extend(result.new_steps.into_iter().rev());
    }
    false
}

/// `_clear_to_pending_combat`: o aborto durante uma defesa primária, antes da batalha resolver,
/// descarta o trabalho de reação e deixa o combate (e o `SetActor` que devolve a vez ao atacante,
/// logo acima dele) para resolver com a defesa escolhida. Sem `ResolveCombat` na pilha antes de
/// uma fronteira (a defesa já resolveu: o aborto é de uma ação depois do ataque), não faz nada.
fn clear_to_pending_combat(st: &mut State) -> bool {
    if !st.ctx.truthy(Key::DefenseCardId) || !st.ctx.truthy(Key::IsPrimaryDefense) {
        return false;
    }
    let Some(combat) = st
        .stack
        .iter()
        .rposition(|f| f.step.is_abort_boundary() || matches!(f.step, Step::ResolveCombat { .. }))
        .filter(|&i| matches!(st.stack[i].step, Step::ResolveCombat { .. }))
    else {
        return false;
    };
    let restore = st.stack.get(combat + 1).is_some_and(|f| {
        matches!(
            f.step,
            Step::SetActor {
                actor: UnitRef::Key(Key::PreDefenseActor),
                ..
            }
        )
    });
    let target = combat + usize::from(restore);
    while st.stack.len() - 1 > target {
        // `_discard_aborted_step`: a ação aninhada descartada devolve o contexto dela.
        if let Some(Frame {
            step: Step::RestoreActionContext { .. },
            ..
        }) = st.stack.pop()
        {
            st.ctx.restore_action_context();
        }
    }
    true
}

/// `_clear_after_abort`: descarta o resto da ação até a fronteira do turno.
pub(crate) fn clear_after_abort(st: &mut State) {
    if clear_to_pending_combat(st) {
        return;
    }
    // `_clear_to_finalize` com `_discard_aborted_step`: a ação aninhada descartada devolve o
    // contexto dela; a de outro herói segura o aborto e a ação de fora continua.
    while let Some(top) = st.stack.last() {
        match top.step {
            Step::RestoreActionContext {
                other_hero_action: true,
            } => return,
            Step::RestoreActionContext { .. } => st.ctx.restore_action_context(),
            ref s if s.is_abort_boundary() => break,
            _ => {}
        }
        st.stack.pop();
    }
    while st.ctx.get(Key::ActionContextStack).is_some() {
        st.ctx.restore_action_context();
    }
    st.ctx.remove(Key::RepeatedAction);
}

/// `GameSession._resolution_owner_id`: a unidade dona da resolução (o herói de
/// `resolution_owner`, senão quem age); `None` sem ninguém agindo.
pub fn rollback_owner(st: &State) -> Option<EntityId> {
    let actor = st.current_actor?;
    Some(st.resolution_owner.map_or(actor, |h| st.hero_entity(h)))
}

/// `GameSession._is_owner_input`: o pedido é do dono da resolução, endereçado a ele ou, no caso
/// do Hanu, remapeado para quem o controla (`controlled_hero_id`).
pub fn is_owner_input(st: &State, request: &Request, owner: EntityId) -> bool {
    let is_owner = |h: u8| st.hero_entity(h) == owner;
    matches!(request.player, Player::Hero(h) if is_owner(h))
        || request.controlled.is_some_and(is_owner)
}

/// A parte de `GameSession._manage_rollback` (`engine/session.py`) que muda o jogo: um pedido a
/// outro jogador no turno de alguém é fronteira (`rollback_reanchor_pending`), e então o
/// `ConfirmResolutionStep` do dono se completa sozinho; um pedido de ação do dono (que não seja
/// só confirmar) desfaz a marca. A foto e o `can_rollback` são da sessão (`session.rs`).
fn manage_rollback(st: &mut State, player: Player, confirm_only: bool) {
    let Some(owner) = rollback_owner(st) else {
        return;
    };
    if st.ctx.truthy(Key::RollbackFrozen) {
        return;
    }
    if !matches!(player, Player::Hero(h) if st.hero_entity(h) == owner) {
        st.ctx.set(Key::RollbackReanchorPending, Val::Bool(true));
    } else if !confirm_only {
        st.ctx.remove(Key::RollbackReanchorPending);
    }
}

/// `_action_controller` (The Ultimate Trick, Hanu): se `player` resolve o próprio turno na carta
/// que um CONTROL_NEXT_ACTION ativo mira, devolve o herói que o controla. Só muda quem responde:
/// as opções e a legalidade já foram calculadas em relação a quem age. Vale o turno inteiro dele
/// (ações aninhadas da carta, pedidos fora de carta), e só com ele como dono da resolução: uma
/// ação forçada nele no turno de outro (a defesa que a Whisper o faz mover) ele responde sozinho.
#[inline(never)]
fn action_controller(st: &State, player: Player) -> Option<u8> {
    let Player::Hero(h) = player else { return None };
    let actor = st.hero_entity(h);
    if st.current_actor != Some(actor) || st.resolution_owner != Some(h) {
        return None;
    }
    let card = st.heroes[h as usize].current?;
    st.active_effects
        .iter()
        .find(|e| {
            e.effect_type == EffectType::ControlNextAction
                && e.is_active
                && e.scope.origin == Some(actor)
                && e.controlled_card == Some(card)
        })
        .and_then(|e| st.hero_of(e.source))
}

/// `process_stack`: o pedido de quem é controlado vai para quem o controla, com o herói
/// controlado em `controlled_hero_id`.
#[inline(never)]
fn remap_to_controller(st: &mut State, player: Player) {
    let (Some(controller), Player::Hero(controlled)) = (action_controller(st, player), player)
    else {
        return;
    };
    let numbers = st.numbers();
    if let Some(request) = st.request.as_mut() {
        request.player = Player::Hero(controller);
        request.controlled = Some(controlled);
        if numbers {
            request
                .context
                .push(("controlled_hero_id", V::Hero(controlled).into()));
        }
    }
}
