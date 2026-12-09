//! A busca (B8): ISMCTS de uma perspectiva só, com a regra de bolso jogando por todos.
//!
//! Referência: `automata/search/ismcts/engine.py` (`search`, `_simulate`, `_rollout`,
//! `_Simulator`), `node.py`, `strategy.py` (a trava e `skip_settled_roots`), `continuation.py` e
//! `heuristic.py` (`HeuristicPrior`, `HeuristicLeafEvaluator`). Desenho em
//! `docs/pesquisa/bot-no-rust.md`, seção 3.
//!
//! **Uma busca** é uma decisão: a raiz é o planejamento de um herói ou um pedido de resposta; o
//! gerador de sorteio da busca nasce da semente de 256 bits do time e gasta as mesmas palavras do
//! `random.Random` do Python, na mesma ordem. Cada simulação (1) sorteia o oculto (`determinize`,
//! B7), (2) desce a árvore (UCB1, ou PUCT na raiz com o prior da regra de bolso, e abertura
//! progressiva), (3) na expansão aplica o lance e joga **2 rodadas** com a regra de bolso por todos
//! (a continuação), (4) dá a nota da folha (`Leaf`) ou 1/0 se o jogo acabou, (5) soma o valor em
//! todo o caminho. Depois a trava (`lock`) escolhe o lance entre as estatísticas da raiz.
//!
//! **Quem decide dentro da simulação.** Os heróis que o time dono da busca controla (`owned`) são
//! os nós MAX; todo o resto (os outros heróis, o time inimigo, a fase de upgrade) responde pela
//! regra de bolso do time (`Thumb::for_team`), que é **um** `HeuristicAgent` por time com **um**
//! gerador, gasto por todos os heróis e por todos os papéis (ambiente, continuação, prior).
//!
//! **Memória.** Tudo é limitado: a árvore tem no máximo `iterações + 1` nós (uma expansão por
//! simulação) e `iterações` não passa de `MAX_ITERATIONS`; os espaços de trabalho (a lista de
//! lances, as notas, o caminho, os conjuntos das guardas) são reaproveitados de uma decisão para a
//! outra; cada simulação trabalha numa cópia do estado (os blocos grandes são `Arc`, copiados só
//! ao escrever) que morre no fim dela. Nada cresce com o número de decisões.

mod bot;
mod engine;
mod guard;
mod hybrid;
mod key;
mod leaf;
mod lock;
mod pool;
mod tree;

pub use bot::{BotError, DEADLINE_FRACTION, MAX_WORKERS, SearchBot, SearchBotConfig};
pub use engine::Decision;
pub use hybrid::{HybridLeaf, NetValue, Reach, StableValue};
pub use key::{Key, hand_keys, request_keys};
pub use leaf::{Leaf, LeafAt, Material, Recorded, public_material};
pub use lock::{MIN_VISITS, Stat};
pub use pool::{NetPool, PooledNet};

use goa2::domain::board::Team;
use goa2::domain::state::{Game, State};
use goa2::engine::{Player, ReqKind};
use goa2::error::InputError;
use goa2::py::PyRandom;
use std::fmt;
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use crate::determinize;
use crate::thumb::Thumb;

/// A trava só vale com `evidence_z`: o `z` de produção (`PROD_EVIDENCE_Z`).
pub const PROD_EVIDENCE_Z: f64 = 3.0;

/// O teto de simulações por decisão (e com ele o da árvore: `MAX_ITERATIONS + 1` nós). A produção
/// usa 9; as medidas do B0, até 32.
pub const MAX_ITERATIONS: u32 = 4096;

/// `SearchConfig` da produção (a do gerador hybrid: `--hybrid --iterations N`, folha de continuação
/// de 2 rodadas).
#[derive(Clone, Debug, PartialEq)]
pub struct SearchConfig {
    /// Simulações por decisão (`iterations`).
    pub iterations: u32,
    /// `uct_c`: o termo de exploração do UCB1 fora da raiz.
    pub uct_c: f64,
    /// `puct_c`: o peso do prior fora da raiz (0: o prior só ordena a abertura).
    pub puct_c: f64,
    /// `root_puct_c`: o peso do prior na raiz.
    pub root_puct_c: Option<f64>,
    /// `widening_c`, `widening_alpha`: a abertura progressiva fora da raiz.
    pub widening_c: f64,
    pub widening_alpha: f64,
    /// `root_widening_c`, `root_widening_alpha`: a da raiz.
    pub root_widening_c: Option<f64>,
    pub root_widening_alpha: Option<f64>,
    /// `cutoff_limit` em rodadas: quantas rodadas a continuação joga.
    pub cutoff_rounds: u16,
    /// `max_advance_steps`: voltas do laço por simulação.
    pub max_advance_steps: u32,
    /// `max_advance_transitions`: transições por avanço.
    pub max_advance_transitions: u32,
    /// `max_forced_decisions`: decisões forçadas por caminho.
    pub max_forced_decisions: u32,
    /// `use_prior`: o prior da regra de bolso ordena a abertura e pesa na raiz.
    pub use_prior: bool,
    /// `evidence_z`: o `z` da trava (`None`: joga o filho mais robusto).
    pub evidence_z: Option<f64>,
    /// `skip_settled_roots`: não simula a raiz em que o prior tem um favorito só (só vale com
    /// menos de `2 * MIN_VISITS` simulações e a trava ligada: uma busca mais longa poderia
    /// desmentir o favorito).
    pub skip_settled_roots: bool,
}

impl SearchConfig {
    /// A configuração do bot do servidor ao vivo (`bot_factory.agent_for_spec`, o `ismcts`
    /// clássico): `SearchConfig(iterations=…, cutoff_limit=horizon)` com o resto no padrão do
    /// Python (sem o PUCT da raiz nem a abertura própria dela, que são do bot de rede) e a
    /// trava ligada (`evidence_z=PROD_EVIDENCE_Z`). **Sem** `skip_settled_roots`: a fábrica do
    /// servidor não o liga, a busca simula toda raiz com mais de um lance.
    pub fn classic(iterations: u32, horizon: u16) -> SearchConfig {
        SearchConfig {
            iterations,
            uct_c: 1.4,
            puct_c: 0.0,
            root_puct_c: None,
            widening_c: 2.0,
            widening_alpha: 0.5,
            root_widening_c: None,
            root_widening_alpha: None,
            cutoff_rounds: horizon,
            max_advance_steps: 10_000,
            max_advance_transitions: 1024,
            max_forced_decisions: 256,
            use_prior: true,
            evidence_z: Some(PROD_EVIDENCE_Z),
            skip_settled_roots: false,
        }
    }

    /// A configuração do gerador de produção com `iterations` simulações (9 na produção).
    pub fn production(iterations: u32) -> SearchConfig {
        SearchConfig {
            iterations,
            uct_c: 1.4,
            puct_c: 0.0,
            root_puct_c: Some(1.5),
            widening_c: 2.0,
            widening_alpha: 0.5,
            root_widening_c: Some(1.0),
            root_widening_alpha: Some(0.5),
            cutoff_rounds: 2,
            max_advance_steps: 10_000,
            max_advance_transitions: 1024,
            max_forced_decisions: 256,
            use_prior: true,
            evidence_z: Some(PROD_EVIDENCE_Z),
            skip_settled_roots: iterations < 2 * MIN_VISITS,
        }
    }

    fn validate(&self) -> Result<(), SearchError> {
        if self.iterations == 0 {
            return Err(SearchError::Config("iterations must be positive"));
        }
        if self.iterations > MAX_ITERATIONS {
            return Err(SearchError::Config("iterations above the tree ceiling"));
        }
        if self.max_advance_steps < 1 {
            return Err(SearchError::Config("max_advance_steps must be positive"));
        }
        if self.skip_settled_roots
            && (self.evidence_z.is_none() || self.iterations >= 2 * MIN_VISITS)
        {
            return Err(SearchError::Config(
                "skip_settled_roots is only sound for an evidence search with fewer than 16 simulations",
            ));
        }
        Ok(())
    }
}

/// Por que a busca não saiu. No Python quase todos são exceções que derrubam a partida do gerador;
/// aqui voltam como `Err` e quem chama decide (o `SearchBot` guarda a falha e a partida é
/// descartada).
#[derive(Clone, Debug, PartialEq)]
pub enum SearchError {
    /// A configuração não vale.
    Config(&'static str),
    /// A raiz sem lance nenhum (`ValueError`).
    NoLegal,
    /// A raiz não é a decisão que o chamador disse, ou os lances dele não são os do motor
    /// (`RootMismatchError`).
    RootMismatch(&'static str),
    /// O sorteio do oculto não saiu.
    Determinize(determinize::Error),
    /// O motor recusou uma entrada da simulação.
    Engine(InputError),
    /// A simulação não anda: uma guarda disparou (`SearchProgressionError`).
    Progression {
        reason: &'static str,
        phase: &'static str,
        round: u16,
        turn: u8,
        stack_depth: usize,
        top_step: Option<String>,
    },
    /// Mais voltas do laço que o teto (`SearchAdvanceLimitExceeded`).
    AdvanceLimit { steps: u32 },
    /// O jogo acabou sem vencedor que o time reconheça (`terminal_reward` falha fechada).
    NoWinner,
    /// A regra de bolso não respondeu a um pedido da simulação.
    NoAnswer(&'static str),
    /// A continuação escolheu um lance fora dos legais (`ValueError`).
    IllegalContinuation,
    /// A folha não deu uma nota válida.
    Leaf(&'static str),
    /// A tradução ou a rede recusou a posição da folha.
    Value(String),
    /// A nota da folha fora de [-1, 1] ou não finita (`LeafEvaluation`).
    LeafRange(f64),
    /// A árvore passou do teto de nós (a rede de segurança: o laço não deixa).
    TreeFull { nodes: usize },
    /// O prazo da decisão passou antes de qualquer simulação acabar (`SearchDeadlineExceeded`:
    /// com ao menos uma simulação completa a busca devolve o que tem).
    Deadline,
    /// Quem chamou pediu para parar (a partida fechou ou foi apagada no meio da busca).
    Cancelled,
    /// Um caso que a busca não espera.
    Internal(&'static str),
}

impl fmt::Display for SearchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SearchError::Config(why) => write!(f, "configuração da busca inválida: {why}"),
            SearchError::NoLegal => f.write_str("a raiz da busca não tem lance"),
            SearchError::RootMismatch(why) => write!(f, "a raiz não confere: {why}"),
            SearchError::Determinize(e) => write!(f, "{e}"),
            SearchError::Engine(e) => write!(f, "o motor recusou a simulação: {e}"),
            SearchError::Progression {
                reason,
                phase,
                round,
                turn,
                stack_depth,
                top_step,
            } => write!(
                f,
                "a simulação não anda ({reason}): fase {phase}, rodada {round}, turno {turn}, pilha {stack_depth}, topo {}",
                top_step.as_deref().unwrap_or("-")
            ),
            SearchError::AdvanceLimit { steps } => {
                write!(f, "mais de {steps} voltas do laço numa simulação")
            }
            SearchError::NoWinner => f.write_str("o jogo acabou sem vencedor reconhecido"),
            SearchError::NoAnswer(what) => write!(f, "a regra de bolso não respondeu: {what}"),
            SearchError::IllegalContinuation => {
                f.write_str("a continuação escolheu um lance fora dos legais")
            }
            SearchError::Leaf(why) => write!(f, "a folha não deu nota: {why}"),
            SearchError::Value(why) => write!(f, "a folha não conseguiu avaliar a posição: {why}"),
            SearchError::LeafRange(v) => write!(f, "a nota da folha {v} não está em [-1, 1]"),
            SearchError::TreeFull { nodes } => write!(f, "a árvore passou de {nodes} nós"),
            SearchError::Deadline => f.write_str("ISMCTS decision deadline exceeded"),
            SearchError::Cancelled => f.write_str("a busca foi cancelada"),
            SearchError::Internal(what) => write!(f, "erro interno da busca: {what}"),
        }
    }
}

impl std::error::Error for SearchError {}

impl From<determinize::Error> for SearchError {
    fn from(e: determinize::Error) -> SearchError {
        SearchError::Determinize(e)
    }
}

/// Qual decisão é a raiz (`RootTarget`).
#[derive(Copy, Clone, Debug, PartialEq)]
pub enum RootKind {
    /// O planejamento de `hero`.
    Card { hero: u8 },
    /// O pedido em aberto, de `kind` e para `player`.
    Input { kind: ReqKind, player: Player },
}

/// A raiz: a decisão e quem a decide.
#[derive(Copy, Clone, Debug)]
pub struct Root<'a> {
    pub kind: RootKind,
    /// `owned_hero_ids`: os heróis que o time dono da busca controla; só as decisões deles são
    /// nós da árvore. No planejamento, só o herói; num pedido, quem pode responder.
    pub owned: &'a [u8],
    /// `decision_owner_hero_id`: o herói em nome de quem se busca (a perspectiva do sorteio do
    /// oculto); o primeiro de `owned`.
    pub owner: u8,
}

/// O que uma decisão de busca pede: o jogo e o estado, a raiz, os lances, a configuração e a
/// semente de 256 bits da busca do time.
#[derive(Copy, Clone, Debug)]
pub struct Query<'a> {
    pub game: &'a Game,
    pub st: &'a State,
    pub root: Root<'a>,
    /// Os lances na ordem de quem chama (a do desempate); têm de ser os do motor (a raiz confere).
    pub legal: &'a [Key],
    pub cfg: &'a SearchConfig,
    /// Em bytes, o mais significativo primeiro: o gerador da busca nasce dela a cada decisão.
    pub seed: &'a [u8],
}

/// Por que uma raiz não foi simulada.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Skipped {
    /// Um lance só: nada a escolher.
    Singleton,
    /// O prior tem um favorito só e a busca é curta demais para desmenti-lo (`skip_settled_roots`).
    Settled,
}

/// O que a busca decidiu.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Outcome {
    /// O filho mais robusto (`result.best_key`), índice em `legal`.
    pub best: usize,
    /// O lance depois da trava (`StrategyResult.selected_index`), índice em `legal`.
    pub selected: usize,
    /// Por que não houve simulação, se não houve.
    pub skipped: Option<Skipped>,
    /// Simulações feitas.
    pub simulations: u32,
}

/// O que uma simulação deixou, para quem quer conferir (`Watch`).
#[derive(Copy, Clone, Debug)]
pub struct SimTrace<'a> {
    /// Palavras do gerador da busca gastas desde o começo da decisão: antes e depois da simulação.
    pub words: (u64, u64),
    /// Palavras do gerador da regra de bolso do time (a de herói 0 do time): antes e depois.
    pub agent_words: (u64, u64),
    /// O índice (em `legal`) da opção da raiz que levou a visita.
    pub child: Option<usize>,
    /// O valor devolvido à raiz, em [0, 1].
    pub value: f64,
    /// Quantos nós abaixo da raiz a visita passou.
    pub depth: usize,
    /// As notas das folhas pedidas, na ordem.
    pub leaves: &'a [f64],
}

/// Quem quer ver cada simulação. Desligado (`()`) some na compilação.
pub trait Watch {
    fn simulated(&mut self, _trace: &SimTrace<'_>) {}
}

impl Watch for () {}

/// O que manda na busca por fora dela: o prazo e o pedido de parar (o servidor ao vivo; a geração
/// não usa e não paga nada por isso).
#[derive(Copy, Clone, Debug, Default)]
pub struct Control<'a> {
    /// A hora em que a busca para, devolvendo as simulações que já acabaram (`deadline` do Python,
    /// 90% do prazo da decisão). Sem nenhuma simulação completa, o erro é `Deadline`.
    pub deadline: Option<Instant>,
    /// Quando alguém liga (a partida fechou, o servidor está saindo), a busca acaba com
    /// `Cancelled` no próximo ponto de conferência.
    pub cancel: Option<&'a AtomicBool>,
}

impl Control<'_> {
    fn active(&self) -> bool {
        self.deadline.is_some() || self.cancel.is_some()
    }
}

/// As regras de bolso da busca: a do time (ambiente, continuação e prior de toda opção) e,
/// opcionalmente, outra só para o prior da raiz (`root_prior` do Python: o agente do servidor a
/// cria com `exact_cards`, que pergunta ao motor o que cada carta oferece, caro demais para
/// dentro da simulação). Sem a segunda, a da raiz é a do time.
pub struct Thumbs<'a> {
    pub policy: &'a mut Thumb,
    pub root: Option<&'a mut Thumb>,
}

/// O que as guardas e o laço da busca reaproveitam entre as simulações e as decisões.
#[derive(Debug, Default)]
pub(crate) struct Scratch {
    pub(crate) guard: guard::Guard,
    /// Os lances do nó em curso, as notas, a ordem de abertura, os empatados da seleção, o caminho.
    pub(crate) legal: Vec<Key>,
    /// Os lances da continuação (o laço de `rollout`, que corre dentro da descida).
    pub(crate) legal_roll: Vec<Key>,
    pub(crate) weights: Vec<f64>,
    /// As notas do prior da raiz (antes do softmax), que ordenam a abertura da raiz.
    pub(crate) root_weights: Vec<f64>,
    /// O softmax das notas do nó fora da raiz (só com `puct_c > 0`).
    pub(crate) node_priors: Vec<f64>,
    pub(crate) option_scores: Vec<f64>,
    pub(crate) priors: Vec<f64>,
    pub(crate) order: Vec<u32>,
    pub(crate) top: Vec<usize>,
    pub(crate) path: Vec<tree::NodeId>,
    pub(crate) leaves: Vec<f64>,
    /// As estatísticas da raiz, alinhadas a `legal`, e o prior dela.
    pub(crate) root_stats: Vec<Option<Stat>>,
}

impl Scratch {
    /// Os bytes que os espaços de trabalho seguram (a capacidade reservada).
    pub(crate) fn bytes(&self) -> usize {
        use std::mem::size_of;
        self.guard.bytes()
            + (self.legal.capacity() + self.legal_roll.capacity()) * size_of::<Key>()
            + (self.weights.capacity()
                + self.root_weights.capacity()
                + self.node_priors.capacity()
                + self.option_scores.capacity()
                + self.priors.capacity()
                + self.leaves.capacity())
                * size_of::<f64>()
            + self.order.capacity() * size_of::<u32>()
            + self.top.capacity() * size_of::<usize>()
            + self.path.capacity() * size_of::<tree::NodeId>()
            + self.root_stats.capacity() * size_of::<Option<Stat>>()
    }
}

/// A busca: a árvore e os espaços de trabalho, reaproveitados de uma decisão para a outra.
#[derive(Debug, Default)]
pub struct Search {
    tree: tree::Tree,
    scratch: Scratch,
    /// O prior da raiz da última decisão (alinhado a `legal`), se houve.
    has_priors: bool,
}

impl Search {
    pub fn new() -> Search {
        Search::default()
    }

    /// O prior (softmax das notas da regra de bolso) de cada opção da raiz da última decisão, na
    /// ordem de `legal`; vazio se a busca não pontuou (um lance só, sem prior).
    pub fn priors(&self) -> &[f64] {
        if self.has_priors {
            &self.scratch.priors
        } else {
            &[]
        }
    }

    /// As estatísticas de cada filho da raiz da última decisão, na ordem de `legal` (`None`: a
    /// opção não ganhou filho).
    pub fn root_stats(&self) -> &[Option<Stat>] {
        &self.scratch.root_stats
    }

    /// A raiz da última decisão: visitas e as duas somas.
    pub fn root_total(&self) -> Stat {
        let n = self.tree.node(tree::ROOT);
        Stat {
            visits: n.visits,
            total: n.total,
            total_sq: n.total_sq,
        }
    }

    /// Nós e bytes da árvore da última decisão (a capacidade reservada, o que de fato pesa).
    pub fn tree_size(&self) -> (usize, usize) {
        (self.tree.len(), self.tree.bytes())
    }

    /// Os bytes que a busca segura entre as decisões: a árvore e os espaços de trabalho (a
    /// capacidade reservada). Sobe até o teto da maior decisão vista e daí não passa.
    pub fn bytes(&self) -> usize {
        self.tree.bytes() + self.scratch.bytes()
    }

    /// Uma decisão: a busca de `cfg.iterations` simulações a partir de `st` e a trava.
    ///
    /// - `query`: o estado, a raiz, os lances, a configuração e a semente;
    /// - `thumb`: a regra de bolso **do time** (`Thumb::for_team`): joga o ambiente, a continuação
    ///   e dá o prior;
    /// - `leaf`: a nota da folha.
    pub fn run<W: Watch>(
        &mut self,
        query: &Query<'_>,
        thumb: &mut Thumb,
        leaf: &mut dyn Leaf,
        watch: &mut W,
    ) -> Result<Outcome, SearchError> {
        let thumbs = Thumbs {
            policy: thumb,
            root: None,
        };
        self.run_with(query, thumbs, leaf, watch, Control::default())
    }

    /// `run`, com o prazo, o pedido de parar e a regra de bolso própria do prior da raiz.
    pub fn run_with<W: Watch>(
        &mut self,
        query: &Query<'_>,
        thumbs: Thumbs<'_>,
        leaf: &mut dyn Leaf,
        watch: &mut W,
        control: Control<'_>,
    ) -> Result<Outcome, SearchError> {
        let Thumbs {
            policy: thumb,
            root: root_thumb,
        } = thumbs;
        let Query {
            game,
            st,
            root,
            legal,
            cfg,
            seed,
        } = *query;
        cfg.validate()?;
        self.has_priors = false;
        self.scratch.root_stats.clear();
        let team = game.heroes.get(root.owner as usize).map(|h| h.team).ok_or(
            SearchError::RootMismatch("the decision owner is not a hero"),
        )?;
        self.scratch.guard.max_steps = cfg.max_advance_steps;
        self.scratch.guard.max_transitions = cfg.max_advance_transitions;
        self.scratch.guard.max_forced = cfg.max_forced_decisions;
        let mut engine = engine::Engine {
            game,
            thumb,
            root_thumb,
            leaf,
            control,
            ticks: 0,
            cfg,
            tree: &mut self.tree,
            s: &mut self.scratch,
            rng: PyRandom::from_magnitude_be(seed),
            owned: root.owned,
            owner: root.owner,
            team,
            cur_owner: root.owner,
        };
        let outcome = engine.search(st, root, legal, watch, &mut self.has_priors)?;
        Ok(outcome)
    }
}

/// O time que um herói da partida defende.
pub(crate) fn team_of(game: &Game, hero: u8) -> Option<Team> {
    game.heroes.get(hero as usize).map(|h| h.team)
}
