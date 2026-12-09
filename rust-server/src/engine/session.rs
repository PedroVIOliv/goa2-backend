//! A sessão do jogo ao vivo: uma jogada de jogador (carta, passe, resposta), o resultado dela e
//! os textos de erro que o frontend mostra.
//!
//! Referência: `goa2/engine/session.py` (`GameSession`, `SessionResult`) e os tratadores de
//! `goa2/server/ws.py` (`_handle_commit_card`, `_handle_pass_turn`, `_handle_submit_input`) com as
//! validações de `goa2/server/errors.py`. Sem rede e sem relógio: o servidor só entrega a jogada.
//!
//! O treino não usa a sessão: chama `phases` e `engine` direto, e por isso não paga nada por ela.
//! Fora do `State` fica o que só o jogo ao vivo precisa (`last_phase`, o id do pedido em aberto
//! e a foto do desfazer).
//!
//! **Desfazer** (`GameSession._manage_rollback` e `rollback`): com `GameOptions::undo`, a sessão
//! guarda **uma** foto (`State` clonado, ~5 KB) tirada no primeiro pedido acionável do dono do
//! turno (a âncora), com o `request_id` dele; `rollback` devolve a foto e roda a pilha de novo,
//! e o pedido volta com o id da âncora. As marcas de fronteira e de congelamento
//! (`rollback_reanchor_pending`, `rollback_frozen`) são do motor (`engine::manage_rollback`);
//! aqui só se decide quando a foto cai. Desligado (o padrão), nada é copiado e `can_rollback`
//! nunca aparece.

use crate::data::Action;
use crate::domain::board::Hex;
use crate::domain::state::{CardId, EntityId, Game, Phase, State};
use crate::engine::context::{Key, Val};
use crate::engine::phases;
use crate::engine::starting_positions::{self, PositionError, SwapRequest};
use crate::engine::steps::Step;
use crate::engine::{
    Choice, Player, ReqKind, Sel, process_stack, process_stack_anchored, rollback_owner,
    submit_input,
};
use crate::error::InputError;

use crate::domain::wire::{
    EventType, GameEvent, event_json, player_id, request_json, selection_json,
};
use serde_json::{Map, Value, json};
use std::fmt;
use std::sync::Arc;

/// `SessionResultType`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum ResultType {
    InputNeeded,
    ActionComplete,
    PhaseChanged,
    GameOver,
}

impl ResultType {
    pub fn name(self) -> &'static str {
        match self {
            ResultType::InputNeeded => "INPUT_NEEDED",
            ResultType::ActionComplete => "ACTION_COMPLETE",
            ResultType::PhaseChanged => "PHASE_CHANGED",
            ResultType::GameOver => "GAME_OVER",
        }
    }
}

/// `SessionResult`, já como vai no fio e antes do filtro por jogador.
#[derive(Clone, Debug)]
pub struct SessionResult {
    pub result_type: ResultType,
    pub phase: Phase,
    /// "RED" ou "BLUE", só com a partida acabada.
    pub winner: Option<&'static str>,
    /// `GameEvent.model_dump()` de cada evento, na ordem.
    pub events: Vec<Value>,
    /// `InputRequest.to_dict()` do pedido em aberto, com o `request_id` na frente.
    pub input_request: Option<Value>,
}

/// Por que um comando foi recusado. `Display` dá o texto do `ERROR` (o do Python onde a regra é
/// a mesma). O estado não muda.
#[derive(Clone, Debug, PartialEq)]
pub enum CommandError {
    /// `InvalidPhaseError`.
    WrongPhase {
        expected: &'static str,
        actual: Phase,
    },
    /// `CardNotInHandError`.
    CardNotInHand { card_id: String, hero_id: String },
    /// `NotYourTurnError`.
    NotYourTurn { actual: String, expected: String },
    /// `phases.commit_card`: o herói já jogou a carta do turno.
    AlreadyCommitted { hero_id: String },
    /// `phases.commit_card`: o herói de duas cartas já jogou as duas.
    AlreadyCommittedTwo { hero_id: String },
    /// `phases.commit_card`: o herói de duas cartas já fechou o planejamento.
    AlreadyFinishedPlanning { hero_id: String },
    /// `phases.pass_turn`: o herói já fechou o planejamento.
    AlreadyPassed { hero_id: String },
    /// `phases.pass_turn` com cartas na mão.
    CannotPass { hero_id: String, cards: usize },
    /// `GameSession.advance` no planejamento.
    AdvanceInPlanning,
    /// `handler.submit_input` sem passo esperando.
    NoPendingStep,
    /// `handler.submit_input`: o passo do topo não emitiu pedido.
    NoIssuedRequest,
    /// `handler.submit_input`: o `request_id` não é o do pedido em aberto.
    RequestIdMismatch { got: String, expected: String },
    /// `GameSession.rollback`: sem foto, foto de outro dono, desfazer congelado ou fronteira
    /// depois da âncora.
    NoRollbackSnapshot,
    /// A resposta não é nada que o motor saiba ler: o Python (que aceita qualquer JSON e deixa o
    /// passo pedir de novo) não tem este erro.
    InvalidSelection,
    /// `phases.uncommit_card`: sem carta confirmada neste turno.
    NothingToTakeBack { hero_id: String },
    /// `phases.uncommit_card`: o herói passou (mão vazia).
    PassedNothingToTakeBack { hero_id: String },
    /// `phases.finish_planning` antes de confirmar uma carta.
    FinishBeforeCommit { hero_id: String },
    /// `starting_positions`: a mudança foi recusada.
    Position(PositionError),
    /// A mensagem não tem o que o tratador do `ws.py` exige dela (`ValueError` do tratador).
    BadMessage(&'static str),
    /// `CHEATS_GOLD` recusado. O Python **devolve** estes (`{"type": "ERROR"}` como resposta) em
    /// vez de levantá-los: o servidor ainda manda a `STATE_UPDATE` a todos (`is_returned`).
    Cheats(CheatsError),
}

/// Por que um `CHEATS_GOLD` foi recusado. `Display` é o texto do Python, menos `AmountTooLarge`:
/// o ouro do Rust cabe em 16 bits e o Python não tem teto.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CheatsError {
    Disabled,
    /// O texto do `hero_id` pedido, como o Python o escreveria.
    UnknownHero(String),
    BadAmount,
    AmountTooLarge,
}

impl fmt::Display for CheatsError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CheatsError::Disabled => write!(f, "Cheats are not enabled for this game"),
            CheatsError::UnknownHero(id) => write!(f, "Hero '{id}' not found"),
            CheatsError::BadAmount => write!(f, "Amount must be a positive integer"),
            CheatsError::AmountTooLarge => write!(f, "Amount is too large"),
        }
    }
}

impl CommandError {
    /// O tratador do Python **devolveu** este erro em vez de levantá-lo: o autor recebe o `ERROR`
    /// e, como a jogada é uma mutação, todos recebem a `STATE_UPDATE` (sem eventos).
    pub fn is_returned(&self) -> bool {
        matches!(self, CommandError::Cheats(_))
    }
}

impl From<PositionError> for CommandError {
    fn from(e: PositionError) -> CommandError {
        CommandError::Position(e)
    }
}

impl fmt::Display for CommandError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CommandError::WrongPhase { expected, actual } => {
                write!(
                    f,
                    "Expected phase {expected}, but game is in {}",
                    actual.name()
                )
            }
            CommandError::CardNotInHand { card_id, hero_id } => {
                write!(f, "Card '{card_id}' not in {hero_id}'s hand")
            }
            CommandError::NotYourTurn { actual, expected } => {
                write!(f, "Input expected from '{expected}', not '{actual}'")
            }
            CommandError::AlreadyCommitted { hero_id } => {
                write!(f, "{hero_id} has already committed a card this turn")
            }
            CommandError::AlreadyCommittedTwo { hero_id } => {
                write!(f, "{hero_id} has already committed two cards this turn")
            }
            CommandError::AlreadyFinishedPlanning { hero_id } => {
                write!(f, "{hero_id} has already finished planning this turn")
            }
            CommandError::AlreadyPassed { hero_id } => {
                write!(f, "{hero_id} has already completed planning this turn")
            }
            CommandError::CannotPass { hero_id, cards } => {
                write!(f, "{hero_id} cannot pass while holding {cards} card(s)")
            }
            CommandError::AdvanceInPlanning => write!(
                f,
                "Cannot advance() during PLANNING. Use commit_card() or pass_turn()."
            ),
            CommandError::NoPendingStep => write!(f, "No pending step to receive input"),
            CommandError::NoIssuedRequest => {
                write!(f, "The pending step has not issued an input request")
            }
            CommandError::RequestIdMismatch { got, expected } => write!(
                f,
                "Input response request_id {} does not match pending request {}",
                py_repr(got),
                py_repr(expected)
            ),
            CommandError::NoRollbackSnapshot => write!(f, "No rollback snapshot available"),
            CommandError::InvalidSelection => write!(f, "Invalid selection"),
            CommandError::NothingToTakeBack { hero_id } => {
                write!(f, "{hero_id} has no committed card to take back")
            }
            CommandError::PassedNothingToTakeBack { hero_id } => {
                write!(f, "{hero_id} passed (empty hand); nothing to take back")
            }
            CommandError::FinishBeforeCommit { hero_id } => {
                write!(f, "{hero_id} must commit a card before finishing planning")
            }
            CommandError::Position(e) => e.fmt(f),
            CommandError::BadMessage(text) => f.write_str(text),
            CommandError::Cheats(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for CommandError {}

/// `repr()` de um texto do Python (aspas simples, ou duplas se o texto tem só aspas simples).
pub fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::with_capacity(text.len() + 2);
    out.push(quote);
    for c in text.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c if (c as u32) < 0x20 || c as u32 == 0x7f => {
                out.push_str(&format!("\\x{:02x}", c as u32))
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// O que só o jogo ao vivo escolhe na criação da partida. O padrão é tudo desligado (o treino e
/// qualquer partida sem a opção); o servidor liga o que o Python já tem.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct GameOptions {
    /// Foto e âncora do desfazer (`create_rollback_snapshots`).
    pub undo: bool,
}

/// A foto do desfazer (`_rollback_snapshot` e `_rollback_actor_id`). Fica numa `Arc` porque não
/// muda depois de tirada: copiar a sessão (a transação de cada comando) não copia o estado.
#[derive(Debug)]
struct Photo {
    /// O estado no momento da âncora, com o pedido da âncora em aberto e sem eventos.
    state: State,
    /// O `request_id` da âncora: é o que o pedido leva de volta depois do desfazer.
    request_id: u128,
    /// De quem é a foto (`rollback_owner` no momento dela).
    owner: EntityId,
}

/// `GameSession`: o que o jogo ao vivo guarda ao lado do `State`.
#[derive(Clone, Debug)]
pub struct Session {
    /// `_last_phase`: só o `PHASE_CHANGED` e o planejamento o atualizam, como no Python.
    last_phase: Phase,
    seed: u128,
    /// Quantas vezes a partida voltou por rewind (`ov_rewind`): entra na conta do `request_id`, para
    /// que depois do rewind os ids sejam todos novos, como os `uuid4` do Python. Refazer o log
    /// reconta o mesmo número.
    epoch: u64,
    /// Pedidos já emitidos: gera o `request_id` seguinte.
    issued: u64,
    /// O `request_id` do pedido em aberto (`pending_request_id` do passo do topo).
    request_id: Option<u128>,
    /// O id de cada herói da mesa (o `individual_winner_id` é um deles).
    hero_ids: Vec<&'static str>,
    /// `_create_rollback_snapshots`.
    undo: bool,
    /// Uma foto no máximo: a âncora do trecho atual.
    photo: Option<Arc<Photo>>,
    /// Os pedidos de troca de posição inicial pendentes (`starting_position_requests`): estado de
    /// tela, fora do `State` e fora do log (`starting_positions`). No máximo um por herói que
    /// pede, então a lista é curta.
    swaps: Vec<SwapRequest>,
    /// Pedidos de troca já feitos: gera o id seguinte (`swap_id`).
    swaps_issued: u64,
}

/// O que o log guarda de uma mudança de posição inicial aceita (`record_starting_position`): só a
/// mudança, nunca o pedido.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum PositionRecord {
    /// O herói foi para `to`.
    Move { hero: u8, to: Hex },
    /// `requester` trocou de lugar com `with` (quem respondeu).
    Swap { requester: u8, with: u8 },
}

impl PositionRecord {
    /// A linha do log, sem o `ts`: `{"type", "r": 1, "t": 1, "hero", "sel"}`, como o Python.
    pub fn to_record(self, game: &Game) -> Map<String, Value> {
        let (hero, sel) = match self {
            PositionRecord::Move { hero, to } => (
                hero,
                json!({"destination": {"q": to.q, "r": to.r, "s": to.s()}}),
            ),
            PositionRecord::Swap { requester, with } => (
                requester,
                json!({"swap_with": game.heroes[with as usize].id}),
            ),
        };
        let mut record = Map::new();
        record.insert("type".into(), json!("starting_position"));
        record.insert("r".into(), json!(1));
        record.insert("t".into(), json!(1));
        record.insert("hero".into(), json!(game.heroes[hero as usize].id));
        record.insert("sel".into(), sel);
        record
    }
}

/// Uma trapaça de ouro aceita: quem recebeu e quanto, para o log (`record_cheat_gold`), e o
/// resultado do comando.
#[derive(Clone, Debug)]
pub struct GoldCheat {
    pub target: u8,
    pub amount: u16,
    pub result: SessionResult,
}

/// O id do herói como `&'static str`, para o `winner` do resultado sair sem alocar. Cada id é
/// guardado uma vez para o processo inteiro: o total é o dos heróis do pool, sem teto novo.
fn intern(id: &str) -> &'static str {
    static IDS: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut ids = IDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = ids.iter().find(|k| **k == id) {
        return known;
    }
    let leaked: &'static str = Box::leak(id.to_owned().into_boxed_str());
    ids.push(leaked);
    leaked
}

fn splitmix(mut z: u64) -> u64 {
    z = z.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// O id como o `uuid4().hex` do Python: 32 dígitos hexadecimais, com os bits de versão e variante.
fn id_hex(id: u128) -> String {
    format!("{id:032x}")
}

impl Session {
    pub fn new(game: &Game, st: &State, options: GameOptions) -> Session {
        Session {
            last_phase: st.phase,
            seed: game.seed,
            epoch: 0,
            issued: 0,
            request_id: None,
            hero_ids: game.heroes.iter().map(|h| intern(&h.id)).collect(),
            undo: options.undo,
            photo: None,
            swaps: Vec::new(),
            swaps_issued: 0,
        }
    }

    /// Os pedidos de troca de posição pendentes, para a visão.
    pub fn swap_requests(&self) -> &[SwapRequest] {
        &self.swaps
    }

    /// O que o servidor guarda dos pedidos de troca para a partida sobreviver a um reinício:
    /// quantos pedidos já foram feitos (o contador dos ids) e os que estão pendentes. Sem custo
    /// quando ninguém pediu troca (`(0, [])`).
    pub fn swap_state(&self) -> (u64, &[SwapRequest]) {
        (self.swaps_issued, &self.swaps)
    }

    /// Devolve à sessão refeita do log os pedidos de troca que o disco guardou. Fica só o que
    /// ainda vale: dois heróis da mesa, os dois ainda sem carta confirmada em R1T1 (o que o
    /// `clear_requests` teria apagado). O contador dos ids volta inteiro: um id velho que um
    /// cliente reenvie nunca pode casar com um pedido novo.
    pub fn restore_swaps(&mut self, st: &State, issued: u64, requests: Vec<SwapRequest>) {
        let heroes = self.hero_ids.len();
        self.swaps_issued = issued;
        self.swaps = requests
            .into_iter()
            .filter(|r| {
                usize::from(r.from) < heroes
                    && usize::from(r.to) < heroes
                    && r.from != r.to
                    && starting_positions::eligible(st, r.from)
                    && starting_positions::eligible(st, r.to)
            })
            .collect();
    }

    /// O id do próximo pedido de troca: da semente, do número de voltas e de um contador próprio
    /// (o dos pedidos de resposta não pode andar com um pedido que o log não guarda), com o
    /// formato do `uuid4().hex`. Só conta quando o pedido é aceito.
    fn swap_id(&self) -> u128 {
        let n = self.swaps_issued + 1;
        let lap = self.epoch.wrapping_mul(0xa24b_aed4_963e_e407);
        let a = (self.seed as u64) ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ lap ^ 0x5bd1_e995;
        let b = ((self.seed >> 64) as u64)
            ^ n.wrapping_mul(0xc2b2_ae3d_27d4_eb4f)
            ^ lap.rotate_left(32)
            ^ 0x27d4_eb2f_1656_67c5;
        let id = (u128::from(splitmix(a)) << 64) | u128::from(splitmix(b));
        (id & !(0xf << 76) | (4 << 76)) & !(0x3 << 62) | (0x2 << 62)
    }

    /// A sessão de uma partida refeita depois de `epoch` voltas por rewind (o log conta quantas).
    pub fn with_epoch(mut self, epoch: u64) -> Session {
        self.epoch = epoch;
        self
    }

    /// O próximo `request_id`. Sai da semente da partida, do número de voltas e de um contador:
    /// igual para a mesma partida e único nela. O servidor não depende de o id ser imprevisível
    /// (ele só confere o eco). Sem rewind (`epoch` 0) a conta é a de antes.
    fn next_request_id(&mut self) -> u128 {
        self.issued += 1;
        let lap = self.epoch.wrapping_mul(0xa24b_aed4_963e_e407);
        let a = (self.seed as u64) ^ self.issued.wrapping_mul(0xd1b5_4a32_d192_ed03) ^ lap;
        let b = ((self.seed >> 64) as u64)
            ^ self.issued.wrapping_mul(0x8cb9_2ba7_2f3d_8dd7)
            ^ lap.rotate_left(32);
        let id = (u128::from(splitmix(a)) << 64) | u128::from(splitmix(b ^ 0x5851_f42d_4c95_7f2d));
        (id & !(0xf << 76) | (4 << 76)) & !(0x3 << 62) | (0x2 << 62)
    }

    /// O `request_id` do pedido em aberto.
    pub fn request_id(&self) -> Option<String> {
        self.request_id.map(id_hex)
    }

    /// `InputRequest.to_dict()` do pedido em aberto, sem filtro por jogador: o `request_id` na
    /// frente e o resto como `wire::request_json`. `None` sem pedido.
    pub fn input_request(&self, game: &Game, st: &State) -> Option<Value> {
        let request = st.request.as_ref()?;
        let id = self.request_id?;
        let Value::Object(body) = request_json(game, st, request) else {
            return None;
        };
        let mut out = Map::with_capacity(body.len() + 1);
        out.insert("request_id".into(), Value::String(id_hex(id)));
        out.extend(body);
        Some(Value::Object(out))
    }

    /// `state.winner` / `individual_winner_id` / vidas zeradas (`_determine_winner`), só com a
    /// partida acabada: é o que o `SessionResult` e o `STATE_UPDATE` mostram.
    pub fn winner(&self, st: &State) -> Option<&'static str> {
        if st.phase != Phase::GameOver {
            return None;
        }
        if let Some(hero) = st.individual_winner {
            return self.hero_ids.get(hero as usize).copied();
        }
        if let Some(team) = st.winner {
            return Some(team.name());
        }
        match st.lives {
            [0, _] => Some("BLUE"),
            [_, 0] => Some("RED"),
            _ => None,
        }
    }

    /// `GameSession._manage_rollback`: tira ou derruba a foto e liga o `can_rollback` do pedido em
    /// aberto. `boundary` diz se a marca de fronteira estava de pé no pedido
    /// (`process_stack_anchored`). Desligado, a foto nunca existe e `can_rollback` nunca liga: não
    /// há nada a fazer.
    fn manage_rollback(&mut self, st: &mut State, boundary: bool) {
        if !self.undo {
            return;
        }
        let Some(owner) = rollback_owner(st) else {
            self.photo = None;
            return;
        };
        let Some(request) = &st.request else {
            return;
        };
        if st.ctx.truthy(Key::RollbackFrozen) {
            self.photo = None;
            return;
        }
        // Uma fronteira dentro de um passo (mina, palpite) invalida a foto de antes dela.
        if boundary {
            self.photo = None;
        }
        // Pedido de outro jogador: fronteira do trecho (a marca é posta pelo motor).
        if !crate::engine::is_owner_input(st, request, owner) {
            self.photo = None;
            return;
        }
        // O dono do turno mudou.
        if self.photo.as_ref().is_some_and(|p| p.owner != owner) {
            self.photo = None;
        }
        if self.photo.is_none() {
            // O `ConfirmResolutionStep` herda a foto de um pedido anterior, nunca cria uma.
            let confirm_only = matches!(
                st.stack.last(),
                Some(f) if matches!(f.step, Step::ConfirmResolution { .. })
            );
            if confirm_only {
                return;
            }
            let Some(request_id) = self.request_id else {
                return;
            };
            self.photo = Some(Arc::new(Photo {
                state: st.clone(),
                request_id,
                owner,
            }));
        }
        if let Some(request) = &mut st.request {
            request.can_rollback = true;
        }
    }

    /// Congela o desfazer até o fim da resolução (escolha automática por fim de tempo ou por bot:
    /// `rollback_frozen` e a foto descartada). O motor pula o `ConfirmResolutionStep`.
    pub fn freeze_rollback(&mut self, st: &mut State) {
        st.ctx.set(Key::RollbackFrozen, Val::Bool(true));
        self.photo = None;
    }

    /// Um override trocou o tabuleiro sob o pedido em aberto: o id que o cliente tem deixa de valer
    /// (o Python zera o `pending_request_id` do passo do topo). O pedido refeito ganha outro.
    pub fn forget_request(&mut self) {
        self.request_id = None;
    }

    /// O resultado de uma pilha que um override refez (`advance(None)`): o mesmo `_build_result`.
    pub fn finish_result(&mut self, game: &Game, st: &mut State, boundary: bool) -> SessionResult {
        self.build_result(game, st, boundary)
    }

    /// `_build_result` depois de rodar a pilha; `boundary` vem de `process_stack_anchored`.
    fn build_result(&mut self, game: &Game, st: &mut State, boundary: bool) -> SessionResult {
        self.build_result_keeping(game, st, boundary, None)
    }

    /// `build_result`; com `keep`, um pedido que continua aberto leva o mesmo `request_id` (o passo
    /// que pergunta de novo guarda o `pending_request_id`).
    fn build_result_keeping(
        &mut self,
        game: &Game,
        st: &mut State,
        boundary: bool,
        keep: Option<u128>,
    ) -> SessionResult {
        let events: Vec<Value> = st
            .take_events()
            .iter()
            .map(|e| event_json(game, st, e))
            .collect();
        self.request_id = st
            .request
            .as_ref()
            .map(|_| keep.unwrap_or_else(|| self.next_request_id()));
        self.manage_rollback(st, boundary);
        self.result(game, st, events)
    }

    /// `ROLLBACK`: confere quem pode (`_handle_rollback`) e devolve a foto (`GameSession.rollback`).
    /// O pedido volta com o `request_id` e o `can_rollback` da âncora. O relógio não entra aqui:
    /// ele não está no `State`, então voltar não devolve tempo.
    pub fn rollback(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
    ) -> Result<SessionResult, CommandError> {
        let me = game.heroes[hero as usize].id.clone();
        let Some(actor) = st.current_actor else {
            return Err(CommandError::NotYourTurn {
                actual: me,
                expected: "(no active actor)".into(),
            });
        };
        // Quem responde ao pedido em aberto (`ManagedGame.current_responder`).
        let responder = match &st.request {
            Some(r) => player_id(game, r.player),
            None => game.entity_py_id(&st.entities[actor as usize]),
        };
        if responder != me {
            return Err(CommandError::NotYourTurn {
                actual: me,
                expected: responder,
            });
        }
        if st.ctx.truthy(Key::RollbackFrozen) {
            return Err(CommandError::NoRollbackSnapshot);
        }
        if st.ctx.truthy(Key::RollbackReanchorPending) {
            self.photo = None;
            return Err(CommandError::NoRollbackSnapshot);
        }
        let Some(photo) = self
            .photo
            .clone()
            .filter(|p| rollback_owner(st) == Some(p.owner))
        else {
            self.photo = None;
            return Err(CommandError::NoRollbackSnapshot);
        };
        // A foto continua: o jogador pode voltar de novo depois de escolher outra vez. Os eventos
        // são só os da pilha rodando de novo.
        *st = photo.state.clone();
        process_stack(game, st);
        let events: Vec<Value> = st
            .take_events()
            .iter()
            .map(|e| event_json(game, st, e))
            .collect();
        self.request_id = st.request.as_ref().map(|_| photo.request_id);
        if let Some(request) = &mut st.request {
            request.can_rollback = true;
        }
        Ok(self.result(game, st, events))
    }

    /// `_build_result`.
    fn result(&mut self, game: &Game, st: &State, events: Vec<Value>) -> SessionResult {
        let (result_type, input_request) = if st.phase == Phase::GameOver {
            (ResultType::GameOver, None)
        } else if st.request.is_some() {
            (ResultType::InputNeeded, self.input_request(game, st))
        } else if st.phase != self.last_phase {
            self.last_phase = st.phase;
            (ResultType::PhaseChanged, None)
        } else {
            (ResultType::ActionComplete, None)
        };
        SessionResult {
            result_type,
            phase: st.phase,
            winner: self.winner(st),
            events,
            input_request,
        }
    }

    /// `_check_after_planning`: só roda a pilha se a fase mudou.
    fn after_planning(&mut self, game: &Game, st: &mut State) -> SessionResult {
        if st.phase == self.last_phase {
            drop(st.take_events());
            return SessionResult {
                result_type: ResultType::ActionComplete,
                phase: st.phase,
                winner: None,
                events: Vec::new(),
                input_request: None,
            };
        }
        let boundary = process_stack_anchored(game, st);
        let result = self.build_result(game, st, boundary);
        self.last_phase = st.phase;
        result
    }

    fn require_planning(st: &State) -> Result<(), CommandError> {
        if st.phase == Phase::Planning {
            return Ok(());
        }
        Err(CommandError::WrongPhase {
            expected: "PLANNING",
            actual: st.phase,
        })
    }

    /// `COMMIT_CARD`: fase, carta na mão, depois o motor. `card_id` é o texto que o cliente mandou.
    pub fn commit_card(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        card_id: &str,
    ) -> Result<SessionResult, CommandError> {
        Self::require_planning(st)?;
        let hero_id = game.heroes[hero as usize].id.clone();
        let card = st.heroes[hero as usize]
            .hand
            .iter()
            .copied()
            .find(|c| game.cards[*c as usize].id == card_id);
        let Some(card) = card else {
            return Err(CommandError::CardNotInHand {
                card_id: card_id.to_string(),
                hero_id,
            });
        };
        self.commit(game, st, hero, card)
    }

    fn commit(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        card: CardId,
    ) -> Result<SessionResult, CommandError> {
        // A segunda carta de quem joga duas (Emmitt) não limpa os pedidos de troca de posição.
        let second = st.pending_inputs.iter().any(|(h, _)| *h == hero);
        phases::commit_card(game, st, hero, card).map_err(|e| match e {
            InputError::AlreadyCommitted(h) => CommandError::AlreadyCommitted {
                hero_id: game.heroes[h as usize].id.clone(),
            },
            InputError::AlreadyCommittedTwo(h) => CommandError::AlreadyCommittedTwo {
                hero_id: game.heroes[h as usize].id.clone(),
            },
            InputError::AlreadyFinishedPlanning(h) => CommandError::AlreadyFinishedPlanning {
                hero_id: game.heroes[h as usize].id.clone(),
            },
            // Fase e carta já foram conferidas acima; o resto não é entrada de jogador.
            _ => CommandError::InvalidSelection,
        })?;
        if !second {
            starting_positions::clear_requests(&mut self.swaps, hero);
        }
        Ok(self.after_planning(game, st))
    }

    /// `PASS_TURN`.
    pub fn pass_turn(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
    ) -> Result<SessionResult, CommandError> {
        Self::require_planning(st)?;
        phases::pass_turn(game, st, hero).map_err(|e| {
            let hero_id = game.heroes[hero as usize].id.clone();
            match e {
                InputError::AlreadyCommitted(_) => CommandError::AlreadyPassed { hero_id },
                InputError::HandNotEmpty { .. } => CommandError::CannotPass {
                    hero_id,
                    cards: st.heroes[hero as usize].hand.len(),
                },
                _ => CommandError::InvalidSelection,
            }
        })?;
        starting_positions::clear_requests(&mut self.swaps, hero);
        Ok(self.after_planning(game, st))
    }

    /// `UNCOMMIT_CARD`: a carta confirmada volta para a mão (`GameSession.uncommit_card`). O
    /// resultado é o de qualquer jogada de planejamento que não muda a fase (`ACTION_COMPLETE`,
    /// sem eventos). O Python também recusa quando o relógio travou o planejamento por uma
    /// escolha automática (`planning_locked_by_timeout`): isso é da fatia do relógio (F6).
    pub fn uncommit_card(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
    ) -> Result<SessionResult, CommandError> {
        Self::require_planning(st)?;
        phases::uncommit_card(st, hero).map_err(|e| {
            let hero_id = game.heroes[hero as usize].id.clone();
            match e {
                InputError::PassedNothingToTakeBack(_) => {
                    CommandError::PassedNothingToTakeBack { hero_id }
                }
                InputError::NothingCommitted(_) => CommandError::NothingToTakeBack { hero_id },
                _ => CommandError::InvalidSelection,
            }
        })?;
        Ok(self.after_planning(game, st))
    }

    /// `FINISH_PLANNING` (`GameSession.finish_planning`).
    pub fn finish_planning(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
    ) -> Result<SessionResult, CommandError> {
        Self::require_planning(st)?;
        phases::finish_planning(game, st, hero).map_err(|e| match e {
            InputError::FinishBeforeCommit(h) => CommandError::FinishBeforeCommit {
                hero_id: game.heroes[h as usize].id.clone(),
            },
            _ => CommandError::InvalidSelection,
        })?;
        Ok(self.after_planning(game, st))
    }

    /// `STARTING_POSITION` (`_handle_starting_position`): `op` é `move`, `request_swap`,
    /// `respond_swap` ou `cancel`. Devolve o que o log deve guardar (só a mudança aceita; pedir,
    /// recusar e cancelar não vão para o log). Em erro nada muda, nem os pedidos pendentes.
    pub fn starting_position(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        data: &Map<String, Value>,
    ) -> Result<Option<PositionRecord>, CommandError> {
        let hero_by_id = |id: &str| game.heroes.iter().position(|h| h.id == id).map(|h| h as u8);
        match data.get("op").and_then(Value::as_str) {
            Some("move") => {
                let to = destination_from_json(data.get("destination"))?;
                starting_positions::apply_position(game, st, hero, Some(to), None)?;
                starting_positions::clear_requests(&mut self.swaps, hero);
                Ok(Some(PositionRecord::Move { hero, to }))
            }
            Some("request_swap") => {
                let Some(target) = data.get("target").and_then(Value::as_str) else {
                    return Err(CommandError::BadMessage("A teammate is required"));
                };
                let id = self.swap_id();
                starting_positions::request_swap(
                    game,
                    st,
                    &mut self.swaps,
                    hero,
                    hero_by_id(target),
                    id,
                )?;
                self.swaps_issued += 1;
                Ok(None)
            }
            Some("respond_swap") => {
                let (Some(request_id), Some(Value::Bool(accept))) = (
                    data.get("request_id").and_then(Value::as_str),
                    data.get("accept"),
                ) else {
                    return Err(CommandError::BadMessage(
                        "A request ID and boolean acceptance are required",
                    ));
                };
                let requester = starting_positions::respond_swap(
                    game,
                    st,
                    &mut self.swaps,
                    hero,
                    request_id,
                    *accept,
                )?;
                Ok(requester.map(|requester| PositionRecord::Swap {
                    requester,
                    with: hero,
                }))
            }
            Some("cancel") => {
                starting_positions::clear_requests(&mut self.swaps, hero);
                Ok(None)
            }
            _ => Err(CommandError::BadMessage(
                "Unknown starting-position operation",
            )),
        }
    }

    /// A mudança de posição de um registro do log (`starting_position`): de confiança, não toca
    /// nos pedidos (o log nunca os guarda).
    pub fn replay_position(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        destination: Option<Hex>,
        swap_with: Option<u8>,
    ) -> Result<(), CommandError> {
        starting_positions::apply_position(game, st, hero, destination, swap_with)?;
        starting_positions::clear_requests(&mut self.swaps, hero);
        if let Some(other) = swap_with {
            starting_positions::clear_requests(&mut self.swaps, other);
        }
        Ok(())
    }

    /// `CHEATS_GOLD` (`_handle_cheats_gold`): `hero_id` (quem recebe, qualquer herói da mesa) e
    /// `amount` (inteiro de 1 a 65535: o ouro do motor tem 16 bits, e o Python não tem teto). As
    /// recusas do Python que são **devolvidas** (`CommandError::is_returned`) vêm antes da fase.
    pub fn cheats_gold(
        &mut self,
        game: &Game,
        st: &mut State,
        data: &Map<String, Value>,
    ) -> Result<GoldCheat, CommandError> {
        if !game.cheats_enabled {
            return Err(CommandError::Cheats(CheatsError::Disabled));
        }
        Self::require_planning(st)?;
        // `data.get("hero_id", "")`: ausente é o texto vazio.
        let wanted = data.get("hero_id").map(py_str).unwrap_or_default();
        let target =
            data.get("hero_id")
                .and_then(Value::as_str)
                .and_then(|id| game.heroes.iter().position(|h| h.id == id))
                .ok_or(CommandError::Cheats(CheatsError::UnknownHero(wanted)))? as u8;
        let amount = match data.get("amount") {
            None => Some(0),
            Some(Value::Number(n)) => n.as_i64(),
            Some(_) => None,
        };
        let amount = match amount {
            Some(n) if n > 0 => {
                u16::try_from(n).map_err(|_| CommandError::Cheats(CheatsError::AmountTooLarge))?
            }
            _ => return Err(CommandError::Cheats(CheatsError::BadAmount)),
        };
        let gold = &mut st.heroes[target as usize].gold;
        *gold = gold.saturating_add(amount);
        let event = GameEvent::new(EventType::GoldGained)
            .actor(st.hero_entity(target))
            .meta("amount", i32::from(amount))
            .meta("reason", "cheat");
        let result = SessionResult {
            result_type: ResultType::ActionComplete,
            phase: st.phase,
            winner: None,
            events: vec![event_json(game, st, &event)],
            input_request: None,
        };
        Ok(GoldCheat {
            target,
            amount,
            result,
        })
    }

    /// `validate_input_turn`, `validate_tie_breaker_scope` e `validate_simultaneous_input_scope`:
    /// quem pode responder ao pedido em aberto. Sem pedido, não confere nada.
    fn check_turn(
        &self,
        game: &Game,
        st: &State,
        hero: u8,
        selection: &Value,
    ) -> Result<(), CommandError> {
        let Some(request) = &st.request else {
            return Ok(());
        };
        let hero_id = &game.heroes[hero as usize].id;
        let not_your_turn = |expected: String| CommandError::NotYourTurn {
            actual: hero_id.clone(),
            expected,
        };
        let player = player_id(game, request.player);
        let allowed = match request.player {
            Player::Simultaneous => true,
            Player::Hero(h) => h == hero,
            Player::Team(t) => game.heroes[hero as usize].team == t,
        };
        if !allowed {
            return Err(not_your_turn(player));
        }
        if request.kind == ReqKind::ChooseActor {
            let tied = request
                .options
                .iter()
                .any(|o| matches!(o, Sel::Entity(e) if st.hero_of(*e) == Some(hero)));
            if !tied {
                return Err(not_your_turn(player));
            }
        }
        if request.player == Player::Simultaneous
            && let Some(target) = selection.get("hero_id").filter(|t| !t.is_null())
            && target.as_str() != Some(hero_id.as_str())
        {
            return Err(not_your_turn(py_str(target)));
        }
        Ok(())
    }

    /// `SUBMIT_INPUT`: vez, fase, `request_id`, resposta; depois roda a pilha.
    pub fn submit(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        request_id: &str,
        selection: &Value,
    ) -> Result<SessionResult, CommandError> {
        self.submit_with(game, st, hero, Some(request_id), selection)
    }

    /// `submit` com o `request_id` como o cliente o mandou: `None` é um que não é texto, que o
    /// Python recusa na validação do `InputResponse` **depois** de conferir de quem é a vez e antes
    /// de qualquer outra conferência.
    pub fn submit_with(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        request_id: Option<&str>,
        selection: &Value,
    ) -> Result<SessionResult, CommandError> {
        self.check_turn(game, st, hero, selection)?;
        let Some(request_id) = request_id else {
            return Err(CommandError::BadMessage("request_id must be a string"));
        };
        if st.phase == Phase::Planning {
            return Err(CommandError::AdvanceInPlanning);
        }
        if st.stack.is_empty() {
            return Err(CommandError::NoPendingStep);
        }
        let Some(expected) = self.request_id.filter(|_| st.request.is_some()) else {
            return Err(CommandError::NoIssuedRequest);
        };
        if request_id != id_hex(expected) {
            return Err(CommandError::RequestIdMismatch {
                got: request_id.to_string(),
                expected: id_hex(expected),
            });
        }
        self.answer(game, st, hero, selection)
    }

    /// `GameSession.advance({"selection": ...})`: a resposta do log (o refazer). Já foi aceita ao
    /// vivo, então é de confiança: não confere a vez nem o `request_id`, só que há um pedido em
    /// aberto e que a resposta é algo que o motor lê.
    pub fn advance(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        selection: &Value,
    ) -> Result<SessionResult, CommandError> {
        if st.phase == Phase::Planning {
            return Err(CommandError::AdvanceInPlanning);
        }
        if st.stack.is_empty() {
            return Err(CommandError::NoPendingStep);
        }
        self.answer(game, st, hero, selection)
    }

    /// `GameSession.advance()` sem resposta (a rota `POST /games/{id}/advance`): roda a pilha de
    /// novo, sem entregar nada a nenhum passo. No planejamento não há pilha para rodar.
    pub fn advance_none(
        &mut self,
        game: &Game,
        st: &mut State,
    ) -> Result<SessionResult, CommandError> {
        if st.phase == Phase::Planning {
            return Err(CommandError::AdvanceInPlanning);
        }
        // Um pedido em aberto que continua em aberto é o mesmo passo perguntando de novo.
        let open = self.request_id.filter(|_| st.request.is_some());
        let boundary = process_stack_anchored(game, st);
        Ok(self.build_result_keeping(game, st, boundary, open))
    }

    /// O fim comum de `submit` e `advance`: lê a resposta, entrega ao passo e roda a pilha.
    fn answer(
        &mut self,
        game: &Game,
        st: &mut State,
        hero: u8,
        selection: &Value,
    ) -> Result<SessionResult, CommandError> {
        let Some(answer) = selection_from_json(game, st, hero, selection) else {
            // `ResolveUpgradesStep` lê qualquer resposta e ignora a que não vale (`_is_legal_upgrade`):
            // o passo roda de novo e pede o mesmo, sem erro para quem respondeu.
            if st
                .request
                .as_ref()
                .is_some_and(|r| r.kind == ReqKind::UpgradePhase)
            {
                st.request = None;
                let boundary = process_stack_anchored(game, st);
                return Ok(self.build_result(game, st, boundary));
            }
            return Err(CommandError::InvalidSelection);
        };
        submit_input(st, answer).map_err(|_| CommandError::InvalidSelection)?;
        let boundary = process_stack_anchored(game, st);
        Ok(self.build_result(game, st, boundary))
    }
}

/// `Hex.model_validate(destination)`: `{q, r, s}` inteiros com soma zero. O texto do erro não é o
/// do pydantic (que é longo e muda com a versão). Coordenada que não cabe em nenhum tabuleiro vira
/// uma casa fora dele (`InvalidSpace`, como o Python, que a aceita como `Hex` e a recusa depois).
fn destination_from_json(value: Option<&Value>) -> Result<Hex, CommandError> {
    const BAD: CommandError = CommandError::BadMessage(
        "Invalid destination: q, r and s must be integers that sum to zero",
    );
    let Some(Value::Object(o)) = value else {
        return Err(BAD);
    };
    let coord = |k: &str| o.get(k).and_then(Value::as_i64);
    let (Some(q), Some(r), Some(s)) = (coord("q"), coord("r"), coord("s")) else {
        return Err(BAD);
    };
    if q.checked_add(r).and_then(|t| t.checked_add(s)) != Some(0) {
        return Err(BAD);
    }
    // `s` de um `Hex` cabe em `i8` com folga, e nenhum mapa chega perto de 60 casas do centro.
    const OFF_BOARD: Hex = Hex::new(60, 60);
    match (i8::try_from(q), i8::try_from(r)) {
        (Ok(q), Ok(r)) if q.abs() <= 60 && r.abs() <= 60 => Ok(Hex::new(q, r)),
        _ => Ok(OFF_BOARD),
    }
}

/// `str()` de um valor JSON, como o Python o escreveria numa mensagem.
pub fn py_str(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => py_value_repr(other),
    }
}

/// `repr()` de um valor JSON lido como objeto do Python: lista e dicionário com aspas simples.
fn py_value_repr(value: &Value) -> String {
    match value {
        Value::String(s) => py_repr(s),
        Value::Null => "None".into(),
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        Value::Array(items) => {
            let items: Vec<String> = items.iter().map(py_value_repr).collect();
            format!("[{}]", items.join(", "))
        }
        Value::Object(map) => {
            let items: Vec<String> = map
                .iter()
                .map(|(k, v)| format!("{}: {}", py_repr(k), py_value_repr(v)))
                .collect();
            format!("{{{}}}", items.join(", "))
        }
        number => number.to_string(),
    }
}

/// `int(texto)` do Python em base 10: espaços nas pontas, sinal opcional, `_` só entre dígitos.
/// ponytail: só dígitos ASCII (o Python aceita qualquer dígito Unicode) e nada além de `i64`.
fn py_int(text: &str) -> Option<i64> {
    let t = text.trim();
    let (negative, digits) = match t.as_bytes().first()? {
        b'-' => (true, &t[1..]),
        b'+' => (false, &t[1..]),
        _ => (false, t),
    };
    if digits.is_empty()
        || digits.starts_with('_')
        || digits.ends_with('_')
        || digits.contains("__")
    {
        return None;
    }
    let mut n: i64 = 0;
    for c in digits.chars().filter(|&c| c != '_') {
        n = n.checked_mul(10)?.checked_add(i64::from(c.to_digit(10)?))?;
    }
    Some(if negative { -n } else { n })
}

fn choice_from(text: &str) -> Option<Choice> {
    [
        Choice::Confirm,
        Choice::Yes,
        Choice::No,
        Choice::Skip,
        Choice::Pass,
        Choice::Respawn,
        Choice::Done,
    ]
    .into_iter()
    .find(|c| c.as_str() == text)
}

/// A `selection` do JSON como `Sel`, para o pedido em aberto. Primeiro entre as opções oferecidas
/// (`wire::selection_json` de cada uma, o mesmo que o pedido mandou); depois, uma coisa que existe
/// mas não foi oferecida: o motor decide o que fazer (em geral o passo pergunta de novo, como o
/// Python). `None` se não é nada que o motor conheça.
///
/// No `UPGRADE_PHASE` a resposta é `{"hero_id", "card_id"}` e vale a carta do herói de `hero_id`
/// (sem ele, de `hero`). Ao vivo o `check_turn` já recusou `hero_id` de outro jogador; no refazer
/// do log, um bot pode ter feito o upgrade de outro bot, e o log grava quem decidiu (como o Python).
pub fn selection_from_json(game: &Game, st: &State, hero: u8, selection: &Value) -> Option<Sel> {
    let request = st.request.as_ref()?;
    if request.kind == ReqKind::UpgradePhase {
        let card_id = selection.get("card_id")?.as_str()?;
        let owner = match selection.get("hero_id").filter(|t| !t.is_null()) {
            Some(target) => {
                let target = target.as_str()?;
                game.heroes.iter().position(|g| g.id == target)? as u8
            }
            None => hero,
        };
        return request.options.iter().copied().find(
            |o| matches!(o, Sel::Card(c) if game.cards[*c as usize].id == card_id && game.card_owner(*c) == Some(owner)),
        );
    }
    if let Some(offered) = request
        .options
        .iter()
        .copied()
        .find(|o| selection_json(game, st, o) == *selection)
    {
        return Some(offered);
    }
    match selection {
        Value::String(text) => {
            // Número como texto: o frontend responde com o `id` da opção ("3"), o bot com o número.
            // `SELECT_NUMBER` (a seleção e o espelho da Razzle) faz `int(selection)` no Python; o
            // caminho de minas (`SELECT_OPTION`) compara `str(selection) == str(índice)`.
            if request.options.iter().any(|o| matches!(o, Sel::Int(_))) {
                let n = if request.kind == ReqKind::SelectNumber {
                    py_int(text)
                } else {
                    text.parse::<i64>().ok().filter(|n| n.to_string() == *text)
                };
                if let Some(n) = n {
                    return Some(Sel::Int(n));
                }
            }
            if let Some(c) = choice_from(text) {
                return Some(Sel::Choice(c));
            }
            if let Ok(a) = serde_json::from_value::<Action>(selection.clone()) {
                return Some(Sel::Action(a));
            }
            if let Some(c) = crate::data::Color::from_name(text) {
                return Some(Sel::Color(c));
            }
            if let Some(r) = crate::data::Rune::from_name(text) {
                return Some(Sel::Rune(r));
            }
            if let Some(e) = st
                .entities
                .iter()
                .position(|e| game.entity_py_id(e) == *text)
            {
                return Some(Sel::Entity(e as u16));
            }
            game.cards
                .iter()
                .position(|c| c.id == *text)
                .map(|c| Sel::Card(c as CardId))
        }
        // `SELECT_NUMBER` faz `int(selection)`: `true` é 1 e um decimal perde a parte fracionária.
        Value::Bool(b) if request.kind == ReqKind::SelectNumber => Some(Sel::Int(i64::from(*b))),
        Value::Number(n) => n
            .as_i64()
            .or_else(|| {
                n.as_f64()
                    .filter(|f| request.kind == ReqKind::SelectNumber && f.abs() < 9.0e18)
                    .map(|f| f as i64)
            })
            .map(Sel::Int),
        Value::Object(o) => {
            let coord = |k: &str| o.get(k)?.as_i64().and_then(|v| i8::try_from(v).ok());
            let (q, r) = (coord("q")?, coord("r")?);
            let hex = crate::domain::board::Hex::new(q, r);
            (coord("s")? == hex.s()).then_some(Sel::Hex(hex))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// `int(texto)` do Python, que a resposta de `SELECT_NUMBER` usa.
    #[test]
    fn py_int_reads_numbers_like_python() {
        for (text, n) in [
            ("3", 3),
            (" 3 ", 3),
            ("+3", 3),
            ("-2", -2),
            ("1_0", 10),
            ("007", 7),
        ] {
            assert_eq!(py_int(text), Some(n), "{text:?}");
        }
        for text in ["", "-", "_1", "1_", "1__0", "abc", "3.0", "1e2", "SKIP"] {
            assert_eq!(py_int(text), None, "{text:?}");
        }
    }

    /// `str()` do Python para o que um cliente torto pode mandar em `type` ou `card_id`.
    #[test]
    fn py_str_writes_json_values_like_python() {
        assert_eq!(py_str(&json!("x")), "x");
        assert_eq!(py_str(&json!(null)), "None");
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(5)), "5");
        assert_eq!(py_str(&json!(1.5)), "1.5");
        assert_eq!(
            py_str(&json!(["a", 1, null, false])),
            "['a', 1, None, False]"
        );
        assert_eq!(py_str(&json!({"a": 1, "b": ["x"]})), "{'a': 1, 'b': ['x']}");
        assert_eq!(py_str(&json!({})), "{}");
        assert_eq!(py_str(&json!(["it's"])), "[\"it's\"]");
    }
}
