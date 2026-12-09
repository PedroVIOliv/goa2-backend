//! O estado da partida e a criação do jogo.
//!
//! Referência: `goa2/domain/state.py`, `goa2/engine/setup.py`.
//! `Game` é o que não muda depois da criação (tabuleiro, cartas, heróis); `State` é o que
//! muda e é copiado pela busca.

use crate::data::{CardDef, CardState, HeroDef, Stat, Tier};
use crate::domain::board::{Board, MinionType, SpawnKind, Team, TileId, ZoneId};
use crate::domain::wire::{Events, GameEvent};
use crate::effects::EffectInfo;
use crate::error::SetupError;
use crate::py::PyRandom;
use serde_json::{Value, json};
use std::ops::Range;
use std::sync::Arc;

pub type CardId = u16;

/// Os itens de um herói (`hero.items`, na ordem do dicionário do Python).
pub type Items = Vec<(Stat, i8)>;

/// `upgrade_reveal_snapshot`: (herói, itens dele de antes da fase de upgrades).
#[derive(Clone, Debug, Default)]
pub struct UpgradeReveal(pub Vec<(u8, Items)>);
pub type EntityId = u16;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum GameType {
    Quick,
    Long,
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Phase {
    Setup,
    Planning,
    Revelation,
    Resolution,
    Cleanup,
    LevelUp,
    GameOver,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Setup => "SETUP",
            Phase::Planning => "PLANNING",
            Phase::Revelation => "REVELATION",
            Phase::Resolution => "RESOLUTION",
            Phase::Cleanup => "CLEANUP",
            Phase::LevelUp => "LEVEL_UP",
            Phase::GameOver => "GAME_OVER",
        }
    }
}

/// Na ordem do `TokenType` da referência: é a ordem em que as fichas ganham número.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum TokenType {
    SmokeBomb,
    Grenade,
    MineBlast,
    MineDud,
    Zombie,
    Pyro,
    Barrier,
    Ice,
    Totem,
    Tree,
    Rock,
    Magma,
    Glitch,
    Illusion,
    Familiar,
}

pub const TOKEN_SUPPLY: [(TokenType, u8, &str); 15] = [
    (TokenType::SmokeBomb, 1, "smoke_bomb"),
    (TokenType::Grenade, 1, "grenade"),
    (TokenType::MineBlast, 2, "mine_blast"),
    (TokenType::MineDud, 2, "mine_dud"),
    (TokenType::Zombie, 4, "zombie"),
    (TokenType::Pyro, 1, "pyro"),
    (TokenType::Barrier, 3, "barrier"),
    (TokenType::Ice, 3, "ice"),
    (TokenType::Totem, 1, "totem"),
    (TokenType::Tree, 3, "tree"),
    (TokenType::Rock, 3, "rock"),
    (TokenType::Magma, 4, "magma"),
    (TokenType::Glitch, 3, "glitch"),
    (TokenType::Illusion, 3, "illusion"),
    (TokenType::Familiar, 1, "familiar"),
];

impl TokenType {
    /// `TokenType.value`: o prefixo do id e o texto dos eventos e pedidos.
    pub fn name(self) -> &'static str {
        TOKEN_SUPPLY[self as usize].2
    }

    /// Mina (`MINE_BLAST` ou `MINE_DUD`): a única ficha que nasce virada para baixo e que se
    /// atravessa (`Token.is_facedown` e `is_passable`, que nenhum passo muda depois).
    pub fn is_mine(self) -> bool {
        matches!(self, TokenType::MineBlast | TokenType::MineDud)
    }

    /// `Token.persists_end_of_round` (`GameSetup`): só estas fichas ficam no fim da rodada.
    pub fn persists_end_of_round(self) -> bool {
        matches!(self, TokenType::Zombie | TokenType::Pyro | TokenType::Tree)
    }
}

impl Team {
    pub fn index(self) -> usize {
        self as usize
    }
    /// O time adversário.
    pub fn other(self) -> Team {
        match self {
            Team::Red => Team::Blue,
            Team::Blue => Team::Red,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Team::Red => "RED",
            Team::Blue => "BLUE",
        }
    }
}

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum EntityKind {
    /// Índice em `Game::heroes`.
    Hero(u8),
    Minion {
        team: Team,
        kind: MinionType,
        lane: u8,
    },
    Token(TokenType),
    /// `Turret` (`domain/models/base.py`): a Turret da Trinkets, uma só, que não é unidade nem
    /// ficha e conta como obstáculo. Fora do tabuleiro quando está removida (o Python a mantém
    /// registrada); só existe nas partidas com a Trinkets (`Game::has_turret`).
    Turret,
    /// `HeroPiece` (`domain/models/unit.py`): uma das peças de um herói de várias peças (a
    /// Razzle), do herói `hero`. O `num` da entidade é o número da peça (1 a `piece_supply`) e o
    /// id do Python é `<herói>_piece_<num>`. O herói em si (`Hero`) nunca está no tabuleiro; só as
    /// peças.
    HeroPiece {
        hero: u8,
    },
}

impl EntityKind {
    /// `get_unit` acha: herói, peça de herói e lacaio (não a ficha nem a Turret).
    pub fn is_unit(self) -> bool {
        matches!(
            self,
            EntityKind::Hero(_) | EntityKind::HeroPiece { .. } | EntityKind::Minion { .. }
        )
    }
}

#[derive(Copy, Clone, Debug)]
pub struct Entity {
    pub kind: EntityKind,
    /// O N do id `prefixo_N` do Python (0 nos heróis).
    pub num: u16,
    /// No tabuleiro: a posição entre as chaves de `entity_locations` do Python (de 0 até o
    /// número de entidades no tabuleiro, sem buracos). Quem entra vai para o fim, quem só muda
    /// de casa fica onde está. Fora do tabuleiro: 0. Ver `State::board_order`.
    pub rank: u16,
    /// Só fichas: `Token.owner_id`, o herói que a colocou por último (fica depois de a ficha
    /// sair do tabuleiro, como no Python). Na Turret: `Turret.owner_id`, e só depois da primeira
    /// colocação (o Python registra a Turret nesse momento, e a visão só a lista a partir daí).
    pub owner: Option<u8>,
    /// Só fichas: `Token.is_immune_to_enemy_actions`, decidido a cada colocação.
    pub immune: bool,
}

impl Entity {
    pub fn new(kind: EntityKind, num: u16) -> Entity {
        Entity {
            kind,
            num,
            rank: 0,
            owner: None,
            immune: false,
        }
    }
}

#[derive(Clone, Debug)]
pub struct GameHero {
    pub id: String,
    pub name: String,
    /// `Hero.title`.
    pub title: Option<String>,
    pub team: Team,
    pub deck: Range<CardId>,
    pub ultimate: Option<CardId>,
    pub spells: Range<CardId>,
    /// As peças do herói de várias peças (`piece_supply`), na ordem de `piece_id(hero, i)`.
    /// Vazio nos outros 31 heróis: o herói é a própria peça.
    pub pieces: Vec<EntityId>,
}

/// O que não muda depois da criação da partida.
#[derive(Clone, Debug)]
pub struct Game {
    pub board: Board,
    pub cards: Vec<CardDef>,
    /// Por carta: o que a tabela de efeitos diz do efeito dela (`None` sem efeito registrado).
    pub effects: Vec<Option<&'static EffectInfo>>,
    pub heroes: Vec<GameHero>,
    pub game_type: GameType,
    pub seed: u128,
    /// `Team.starting_life_counters`: as vidas de cada time no começo (a Energy Drain, do Gydion,
    /// devolve vidas só até aqui).
    pub starting_lives: u8,
    /// `cheats_enabled`: a mesa liga as trapaças na criação (`CHEATS_GOLD`). Só o jogo ao vivo
    /// lê; o treino a deixa desligada.
    pub cheats_enabled: bool,
    /// Alguma carta da mesa lê o `turn_discard_log` (Time Capsule, Future Proof, do Emmitt): só
    /// então o descarte do turno vai para `HeroState::turn_discards`.
    pub tracks_turn_discards: bool,
    /// Alguém na mesa lê as cartas reveladas em público (`public_revealed_cards`): o bot de
    /// regra de bolso, pelo risco de esquiva. Só então a revelação, o descarte e o palpite
    /// escrevem em `HeroState::revealed`: o treino sem bot e o jogo ao vivo sem bot não pagam.
    pub tracks_reveals: bool,
    /// Alguma carta da mesa tem aura de valor (`EffectInfo::stat_auras`): sem ela o cálculo de
    /// um atributo não percorre as cartas ativas dos heróis (só 3 cartas do jogo têm).
    pub has_stat_auras: bool,
    /// Alguma carta da mesa proíbe ações (`EffectInfo::prevents_action`, só a ultimate da
    /// Cordelia): sem ela a consulta de ação permitida não percorre as cartas ativas dos heróis.
    pub has_action_preventer: bool,
    /// Id da carta (o texto do Python) para o `CardId`; só a visibilidade dos eventos usa, e só
    /// a primeira vez que alguém pede (`card_by_id`): o treino não paga nada.
    card_index: std::sync::OnceLock<std::collections::HashMap<String, CardId>>,
}

#[derive(Copy, Clone, Debug)]
pub struct CardInst {
    pub state: CardState,
    pub facedown: bool,
    pub played_this_round: bool,
    pub passive_uses_this_turn: u8,
    /// `initiative_override` (Hurry Up!, do Hanu): a iniciativa impressa no lugar da carta
    /// enquanto ela está NÃO RESOLVIDA; 0 é "sem". Sair do estado limpa (`set_state`).
    pub initiative_override: u8,
}

impl CardInst {
    /// `Card.__setattr__("state", ...)`: qualquer estado que não seja NÃO RESOLVIDA apaga o
    /// `initiative_override`.
    pub fn set_state(&mut self, state: CardState) {
        if state != CardState::Unresolved {
            self.initiative_override = 0;
        }
        self.state = state;
    }
}

pub use crate::engine::active::ActiveEffect;

/// Lista dividida entre as cópias do estado e copiada só ao escrever. Ler é de graça (`Deref`);
/// escrever (`DerefMut`) refaz o bloco se alguma cópia ainda o divide (`Arc::make_mut`). Serve
/// ao que o ensaio de uma opção quase nunca escreve: copiar o estado fica sem esse bloco.
#[derive(Clone, Debug)]
pub struct CowList<T: Clone>(std::sync::Arc<[T]>);

impl<T: Clone> Default for CowList<T> {
    fn default() -> Self {
        CowList(std::sync::Arc::new([]))
    }
}

impl<T: Clone> From<Vec<T>> for CowList<T> {
    fn from(v: Vec<T>) -> Self {
        CowList(v.into())
    }
}

impl<T: Clone> std::ops::Deref for CowList<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.0
    }
}

impl<T: Clone> std::ops::DerefMut for CowList<T> {
    fn deref_mut(&mut self) -> &mut [T] {
        std::sync::Arc::make_mut(&mut self.0)
    }
}

impl<'a, T: Clone> IntoIterator for &'a CowList<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;
    fn into_iter(self) -> Self::IntoIter {
        self.0.iter()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct HeroState {
    pub entity: EntityId,
    pub hand: Vec<CardId>,
    pub discard: Vec<CardId>,
    pub played: Vec<Option<CardId>>,
    pub current: Option<CardId>,
    pub gold: u16,
    pub level: u8,
    pub items: Vec<(Stat, i8)>,
    pub resolved_turn_count: u8,
    /// `rune_slots` (Snorri): a runa de cada vez, da 1 à 4. Vazio até a Inscribe the Runes; o
    /// Python só o escreve inteiro (as 4 de uma vez).
    pub rune_slots: Option<[crate::data::Rune; 4]>,
    /// `extra_turn_card`: a segunda carta revelada de um herói de duas cartas (Emmitt, Alternative
    /// Timelines), até ele devolver uma delas à mão no começo da resolução.
    pub extra: Option<CardId>,
    /// `pending_second_cards[hero]`: a segunda carta confirmada no planejamento.
    pub pending_second: Option<CardId>,
    /// `hero in planning_done`: fechou o planejamento com uma carta só.
    pub planning_done: bool,
    /// `turn_discard_log[hero]`: as cartas que ele descartou neste turno (qualquer origem). Só se
    /// escreve com `Game::tracks_turn_discards`: o treino sem Emmitt não paga nada.
    pub turn_discards: Vec<CardId>,
    /// As cartas deste herói reveladas em público até agora (o `public_revealed_cards` do Python,
    /// sem repetir), na ordem da primeira revelação. Só se escreve com `Game::tracks_reveals`.
    pub revealed: Vec<CardId>,
    /// `wish_cast_count` (Gydion): quantas vezes ele lançou o Wish; no terceiro o time vence.
    pub wish_cast_count: u8,
}

#[derive(Clone, Debug)]
pub struct State {
    pub phase: Phase,
    pub round: u16,
    pub turn: u8,
    pub tie_breaker: Team,
    pub lives: [u8; 2],
    /// Por faixa (índice em `Board::lanes`). `waves`, `battle_zones`, `minions` e
    /// `last_turn_positions` quase não mudam: as cópias do estado (um ensaio por opção) dividem
    /// o bloco (`Arc`), e quem escreve (`Arc::make_mut`) é quem paga a cópia.
    pub waves: std::sync::Arc<[u8]>,
    pub battle_zones: std::sync::Arc<[ZoneId]>,
    pub next_entity_id: u16,
    /// `entities`, `pos` e `occupant` têm o tamanho fixo depois da criação e quase não mudam
    /// numa decisão (só `place` e `remove` os escrevem): as cópias do estado dividem o bloco
    /// (`Arc`), e quem escreve (`Arc::make_mut`) é quem paga a cópia.
    pub entities: std::sync::Arc<[Entity]>,
    /// Por entidade.
    pub pos: std::sync::Arc<[Option<TileId>]>,
    /// Por casa.
    pub occupant: std::sync::Arc<[Option<EntityId>]>,
    /// Mesmo índice de `Game::heroes`. Também dividido entre as cópias do estado: o ensaio de
    /// uma opção quase nunca escreve num herói.
    pub heroes: CowList<HeroState>,
    /// Por carta (`CardId`).
    pub cards: Vec<CardInst>,
    /// Lacaios de cada time, na ordem de criação (a lista só cresce na criação da partida).
    pub minions: std::sync::Arc<[Vec<EntityId>; 2]>,
    /// `token_pool`: todas as fichas de cada tipo (índice em `TOKEN_SUPPLY`), no tabuleiro ou
    /// fora dele, na ordem de criação. Não muda depois da criação da partida, então as cópias
    /// do estado (um ensaio por opção) dividem a mesma lista: eram 16 blocos por cópia.
    pub token_pool: std::sync::Arc<[Vec<EntityId>]>,
    /// Onde cada entidade estava na virada do turno.
    pub last_turn_positions: std::sync::Arc<[Option<TileId>]>,
    pub stack: Vec<crate::engine::Frame>,
    pub ctx: crate::engine::context::Ctx,
    /// O pedido de decisão em aberto (o passo do topo espera a resposta).
    pub request: Option<crate::engine::Request>,
    /// Planejamento, na ordem dos compromissos: (herói, carta ou passe).
    pub pending_inputs: Vec<(u8, Option<CardId>)>,
    /// Heróis que ainda não agiram no turno, na ordem da revelação.
    pub unresolved: Vec<u8>,
    /// `current_actor_id`: em geral um herói, mas a defesa põe o defensor (até lacaio).
    pub current_actor: Option<EntityId>,
    /// `acting_piece_id`: a peça do herói de várias peças que age agora (ligada pelo
    /// `ChooseActingPieceStep`, solta no fim do turno do herói). Guarda o id mais um, para o
    /// `Option` caber em 2 bytes (o `State` fica nos 552): use `acting_piece` e `set_acting_piece`.
    pub acting: Option<std::num::NonZeroU16>,
    pub resolution_owner: Option<u8>,
    pub active_effects: Vec<ActiveEffect>,
    /// Há um efeito de topologia (TOPOLOGY_SPLIT ou TOPOLOGY_ISOLATION) em `active_effects`? Cache
    /// de `active::topology_active`, que o caminho quente consulta a cada vizinha: quem mexe na
    /// lista de efeitos o atualiza (`active::sync_topology`).
    pub topology: bool,
    /// Algum herói da partida é de várias peças (a Razzle). Os outros 31 heróis não pagam pelo
    /// suporte a peças: o caminho quente confere este byte, que já está no cache, antes de olhar
    /// as peças.
    pub multi_piece: bool,
    /// Quantos ensaios envolvem o código agora (0 no jogo de verdade). No Python fica fora
    /// do estado (`probe._depth`); aqui a cópia do ensaio leva o valor + 1.
    pub probe_depth: u8,
    pub heroes_defeated_this_round: Vec<u8>,
    /// `markers`: cada tipo de marcador é um só, colocado em um herói ou na reserva (`None`).
    pub markers: [Option<Marker>; 3],
    /// A ordem em que cada tipo de marcador foi colocado pela primeira vez. No Python o
    /// dicionário `markers` ganha a entrada na primeira colocação e a guarda (com `target_id`
    /// nulo) depois que o marcador volta à reserva: a visão lista todas, nessa ordem.
    pub marker_order: MarkerOrder,
    /// `card_guess`: o palpite de cor em curso (público; fica até outro herói acabar um turno).
    pub card_guess: Option<Box<CardGuess>>,
    pub winner: Option<Team>,
    /// `individual_winner_id`: o herói que venceu sozinho (A Fistful of Coins, do Cutter).
    pub individual_winner: Option<u8>,
    /// `pending_upgrades`: (herói, upgrades que faltam), na ordem do dicionário do Python.
    pub pending_upgrades: Vec<(u8, u8)>,
    /// `upgrade_reveal_snapshot`: os itens de cada herói que subiu de nível, de antes da fase
    /// de upgrades, para a visão dos outros não revelar o que ele escolheu. Vazio (`None`) fora
    /// da fase; guardado numa caixa para não pesar no `State`.
    pub upgrade_reveal: Option<Box<UpgradeReveal>>,
    /// Quem coleta os eventos (`GameEvent`). No Python eles ficam fora do estado; aqui a
    /// partida os guarda até alguém os levar (`take_events`). Desligado por padrão.
    pub events: Events,
}

/// `GameState.card_guess` (`_record_guess_attempt` em `steps/selection.py`): quem adivinha e as
/// tentativas, em ordem de número. Fica no estado, e não no contexto, porque o contexto é
/// limpo no fim do turno antes de a visão sair.
#[derive(Clone, Debug, PartialEq)]
pub struct CardGuess {
    pub guesser: u8,
    pub attempts: Vec<GuessAttempt>,
}

/// Uma tentativa do palpite. `guessed`, `actual` e `correct` só têm valor depois da revelação.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct GuessAttempt {
    pub attempt: u8,
    /// A unidade escolhida como alvo, como o Python grava o `victim_id`: a peça, quando o alvo é
    /// herói de várias peças (o dono da mão sai de `hero_of`).
    pub victim: EntityId,
    pub card: CardId,
    pub guessed: Option<crate::data::Color>,
    pub actual: Option<crate::data::Color>,
    pub correct: Option<bool>,
}

/// `State::marker_order`: os tipos de marcador já colocados alguma vez, na ordem da primeira
/// colocação. Cada vaga ocupa 2 bits de um byte (0 = vazia, senão o tipo mais um): são só três,
/// e assim o `State` não passa dos 552 bytes.
#[derive(Copy, Clone, Debug, Default, PartialEq, Eq)]
pub struct MarkerOrder(u8);

impl MarkerOrder {
    const TYPES: [MarkerType; 3] = [MarkerType::Venom, MarkerType::Poison, MarkerType::Bounty];

    /// Os tipos já colocados, na ordem.
    pub fn iter(self) -> impl Iterator<Item = MarkerType> {
        (0..3).map_while(move |slot| match (self.0 >> (2 * slot)) & 3 {
            0 => None,
            kind => Some(Self::TYPES[usize::from(kind) - 1]),
        })
    }

    pub fn contains(self, marker: MarkerType) -> bool {
        self.iter().any(|m| m == marker)
    }

    /// A primeira colocação cria a entrada; as seguintes não mudam nada.
    pub fn insert(&mut self, marker: MarkerType) {
        let used = self.iter().count();
        if used < 3 && !self.contains(marker) {
            self.0 |= (marker as u8 + 1) << (2 * used);
        }
    }
}

/// `MarkerType` (`domain/models/marker.py`): o índice em `State::markers`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum MarkerType {
    Venom,
    Poison,
    Bounty,
}

impl MarkerType {
    pub fn name(self) -> &'static str {
        match self {
            MarkerType::Venom => "venom",
            MarkerType::Poison => "poison",
            MarkerType::Bounty => "bounty",
        }
    }

    /// `MARKER_EFFECTS`: Venom e Poison somam o valor do marcador em ataque, defesa e
    /// iniciativa; o Bounty não mexe em valor (custa uma vida a mais na derrota).
    pub fn affects(self, stat: crate::data::Stat) -> bool {
        use crate::data::Stat;
        self != MarkerType::Bounty
            && matches!(stat, Stat::Attack | Stat::Defense | Stat::Initiative)
    }
}

/// Um marcador colocado (`Marker`): em quem, com que valor e quem colocou (`None` = "system").
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Marker {
    pub target: EntityId,
    pub value: i8,
    pub source: Option<EntityId>,
}

impl Game {
    /// `CardEffectRegistry.get(card.effect_id)`, já resolvido na criação da partida.
    pub fn effect(&self, card: CardId) -> Option<&'static EffectInfo> {
        self.effects[card as usize]
    }

    /// O herói dono da carta (`get_card_owner`): do baralho, a ultimate ou um feitiço.
    pub fn card_owner(&self, card: CardId) -> Option<u8> {
        self.heroes
            .iter()
            .position(|h| {
                h.deck.contains(&card) || h.ultimate == Some(card) || h.spells.contains(&card)
            })
            .map(|h| h as u8)
    }

    /// A carta pelo id de texto (`Card.id`), ou `None` se o texto não é de carta.
    pub fn card_by_id(&self, id: &str) -> Option<CardId> {
        self.card_index
            .get_or_init(|| {
                self.cards
                    .iter()
                    .enumerate()
                    .map(|(c, def)| (def.id.clone(), c as CardId))
                    .collect()
            })
            .get(id)
            .copied()
    }

    pub fn entity_py_id(&self, e: &Entity) -> String {
        match e.kind {
            EntityKind::Hero(h) => self.heroes[h as usize].id.clone(),
            EntityKind::Minion { .. } => format!("minion_{}", e.num),
            EntityKind::Token(TokenType::MineBlast | TokenType::MineDud) => {
                format!("mine_{}", e.num)
            }
            EntityKind::Token(t) => format!("{}_{}", TOKEN_SUPPLY[t as usize].2, e.num),
            EntityKind::Turret => "trinkets_turret".to_string(),
            EntityKind::HeroPiece { hero } => {
                format!("{}_piece_{}", self.heroes[hero as usize].id, e.num)
            }
        }
    }

    /// A partida tem a Trinkets, logo a Turret.
    pub fn has_turret(&self) -> bool {
        self.heroes.iter().any(|h| h.name == "Trinkets")
    }
}

/// (ondas por faixa, vidas): `GameSetup.get_game_config`.
pub(crate) fn game_config(
    game_type: GameType,
    players: usize,
    lanes: usize,
) -> Result<(u8, u8), SetupError> {
    let (table, waves): (&[(usize, u8)], u8) = match (lanes, game_type) {
        (2, _) => (&[(8, 6), (10, 7)], 7),
        (1, GameType::Quick) => (&[(2, 3), (4, 4), (5, 4), (6, 5)], 3),
        (1, GameType::Long) => (&[(2, 6), (4, 6), (5, 6), (6, 8)], 5),
        _ => return Err(SetupError::Lanes(lanes)),
    };
    let lives = table
        .iter()
        .find(|(p, _)| *p >= players)
        .unwrap_or(table.last().unwrap())
        .1;
    Ok((waves, lives))
}

impl State {
    /// A peça `num` (de 1) do herói `hero`.
    fn new_piece(&mut self, hero: u8, num: u8) -> EntityId {
        let e = self.new_entity(EntityKind::HeroPiece { hero });
        Arc::make_mut(&mut self.entities)[e as usize].num = num as u16;
        e
    }

    fn new_entity(&mut self, kind: EntityKind) -> EntityId {
        let num = match kind {
            EntityKind::Hero(_) | EntityKind::Turret | EntityKind::HeroPiece { .. } => 0,
            _ => {
                self.next_entity_id += 1;
                self.next_entity_id - 1
            }
        };
        // Só a criação da partida chama: o custo de refazer o bloco é de uma vez só.
        let mut entities = self.entities.to_vec();
        entities.push(Entity::new(kind, num));
        self.entities = entities.into();
        let mut pos = self.pos.to_vec();
        pos.push(None);
        self.pos = pos.into();
        (self.entities.len() - 1) as EntityId
    }

    pub fn hero_entity(&self, h: u8) -> EntityId {
        self.heroes[h as usize].entity
    }

    /// `has_board_presence`: o herói (ou uma peça dele) está no tabuleiro.
    #[inline]
    pub fn has_board_presence(&self, game: &Game, h: u8) -> bool {
        self.pos[self.hero_entity(h) as usize].is_some()
            || (self.multi_piece
                && game.heroes[h as usize]
                    .pieces
                    .iter()
                    .any(|&p| self.pos[p as usize].is_some()))
    }

    /// `get_position(hero_id)`: a casa do herói; o de várias peças responde pela peça que age.
    #[inline]
    pub fn hero_pos(&self, h: u8) -> Option<TileId> {
        self.position(self.hero_entity(h))
    }

    /// `get_position(entity_id)`: a casa da entidade. Só o herói de várias peças, que nunca está
    /// no tabuleiro, responde pela peça que age (`acting_piece`), se ela é dele.
    #[inline]
    pub fn position(&self, e: EntityId) -> Option<TileId> {
        match self.pos[e as usize] {
            Some(t) => Some(t),
            None if self.acting.is_some() => self.acting_position(e),
            None => None,
        }
    }

    #[cold]
    #[inline(never)]
    fn acting_position(&self, e: EntityId) -> Option<TileId> {
        let piece = self.board_actor(e);
        (piece != e).then(|| self.pos[piece as usize]).flatten()
    }

    /// `resolve_board_actor`: a entidade que de fato age por `e`. O herói de várias peças, com uma
    /// peça ligada (`acting_piece`) que é dele, age pela peça; o resto, por si mesmo.
    #[inline]
    pub fn board_actor(&self, e: EntityId) -> EntityId {
        match self.acting_piece() {
            None => e,
            Some(p) => self.board_actor_of(e, p),
        }
    }

    /// `acting_piece_id`.
    #[inline]
    pub fn acting_piece(&self) -> Option<EntityId> {
        self.acting.map(|p| p.get() - 1)
    }

    pub fn set_acting_piece(&mut self, piece: Option<EntityId>) {
        self.acting = piece.and_then(|p| std::num::NonZeroU16::new(p + 1));
    }

    #[cold]
    #[inline(never)]
    fn board_actor_of(&self, e: EntityId, piece: EntityId) -> EntityId {
        match (
            self.entities[e as usize].kind,
            self.entities[piece as usize].kind,
        ) {
            (EntityKind::Hero(h), EntityKind::HeroPiece { hero }) if h == hero => piece,
            _ => e,
        }
    }

    /// `pieces_in_supply(...)[0]`: a primeira peça do herói de várias peças fora do tabuleiro
    /// (`None` nos heróis de uma peça).
    pub fn supply_piece(&self, game: &Game, h: u8) -> Option<EntityId> {
        game.heroes[h as usize]
            .pieces
            .iter()
            .copied()
            .find(|&p| self.pos[p as usize].is_none())
    }

    /// `get_piece_ids`: as peças do herói que estão no tabuleiro (a do herói de uma peça é ele
    /// mesmo).
    pub fn piece_ids(&self, game: &Game, h: u8) -> Vec<EntityId> {
        let pieces = &game.heroes[h as usize].pieces;
        if pieces.is_empty() {
            let e = self.hero_entity(h);
            return self.pos[e as usize].map(|_| e).into_iter().collect();
        }
        pieces
            .iter()
            .copied()
            .filter(|&p| self.pos[p as usize].is_some())
            .collect()
    }

    /// Herói da entidade, se ela for um herói; a peça de um herói de várias peças é do herói dela
    /// (`get_hero` resolve o id da peça para o dono).
    pub fn hero_of(&self, e: EntityId) -> Option<u8> {
        match self.entities[e as usize].kind {
            EntityKind::Hero(h) | EntityKind::HeroPiece { hero: h } => Some(h),
            _ => None,
        }
    }

    /// A peça `e` é a que age (`acting_piece`) e é de `actor`, o herói de várias peças: a peça que
    /// age "é você", não "outro herói".
    #[inline]
    pub fn is_acting_piece_of(&self, e: EntityId, actor: EntityId) -> bool {
        self.acting_piece() == Some(e)
            && matches!(
                (self.entities[e as usize].kind, self.entities[actor as usize].kind),
                (EntityKind::HeroPiece { hero }, EntityKind::Hero(h)) if hero == h
            )
    }

    /// `hero_owner_id`: a identidade de jogador de uma entidade. A peça vale pelo herói dela; o
    /// resto, por si.
    #[inline]
    pub fn owner_entity(&self, e: EntityId) -> EntityId {
        if !self.multi_piece {
            return e;
        }
        match self.entities[e as usize].kind {
            EntityKind::HeroPiece { hero } => self.hero_entity(hero),
            _ => e,
        }
    }

    /// `is_hero_unit`: o herói ou uma peça dele (a presença do herói no tabuleiro).
    pub fn is_hero_unit(&self, e: EntityId) -> bool {
        matches!(
            self.entities[e as usize].kind,
            EntityKind::Hero(_) | EntityKind::HeroPiece { .. }
        )
    }

    /// `state.get_hero(current_actor_id)`.
    pub fn actor_hero(&self) -> Option<u8> {
        self.current_actor.and_then(|e| self.hero_of(e))
    }

    /// `get_performing_card`: a carta da ação aninhada em curso, senão a carta do turno do herói.
    pub fn performing_card(&self, h: u8) -> Option<CardId> {
        match self.ctx.some(crate::engine::context::Key::PerformingCardId) {
            Some(&crate::engine::context::Val::Card(c)) => Some(c),
            _ => self.heroes[h as usize].current,
        }
    }

    pub fn team_of(&self, game: &Game, e: EntityId) -> Option<Team> {
        match self.entities[e as usize].kind {
            EntityKind::Hero(h) | EntityKind::HeroPiece { hero: h } => {
                Some(game.heroes[h as usize].team)
            }
            EntityKind::Minion { team, .. } => Some(team),
            EntityKind::Token(_) | EntityKind::Turret => None,
        }
    }

    /// A Turret da Trinkets (`TURRET_ID`), se a partida a tem: no tabuleiro ou não.
    pub fn turret(&self) -> Option<EntityId> {
        self.entities
            .iter()
            .position(|e| e.kind == EntityKind::Turret)
            .map(|e| e as EntityId)
    }

    /// `Hero.return_card_to_hand`: da mesa, do descarte ou do turno de volta à mão.
    pub fn return_card_to_hand(&mut self, h: u8, card: CardId) {
        let hero = &mut self.heroes[h as usize];
        assert!(!hero.hand.contains(&card), "carta já na mão");
        self.cards[card as usize].set_state(CardState::Hand);
        self.cards[card as usize].facedown = false;
        hero.hand.push(card);
        if let Some(slot) = hero.played.iter_mut().find(|c| **c == Some(card)) {
            *slot = None;
        }
        hero.discard.retain(|c| *c != card);
        if hero.current == Some(card) {
            hero.current = None;
        }
    }

    /// `remove_entity`: sai do tabuleiro (continua registrada).
    pub fn remove(&mut self, e: EntityId) {
        let Some(t) = self.pos[e as usize] else {
            return;
        };
        Arc::make_mut(&mut self.pos)[e as usize] = None;
        if self.occupant[t as usize] == Some(e) {
            Arc::make_mut(&mut self.occupant)[t as usize] = None;
        }
        // Como o `del` num dicionário: quem vinha depois sobe uma posição.
        let entities = Arc::make_mut(&mut self.entities);
        let rank = std::mem::take(&mut entities[e as usize].rank);
        for (other, pos) in entities.iter_mut().zip(self.pos.iter()) {
            if pos.is_some() && other.rank > rank {
                other.rank -= 1;
            }
        }
    }

    /// As entidades no tabuleiro, na ordem das chaves de `entity_locations` do Python. É a ordem
    /// em que as unidades são oferecidas numa escolha. A ordem fica em `Entity::rank`, e não
    /// numa lista, para o estado não ter mais um bloco a copiar a cada ensaio.
    pub fn board_order(&self) -> Vec<EntityId> {
        let mut order = vec![0; self.pos.iter().flatten().count()];
        for (e, pos) in self.pos.iter().enumerate() {
            if pos.is_some() {
                order[self.entities[e].rank as usize] = e as EntityId;
            }
        }
        order
    }

    pub fn place(&mut self, e: EntityId, t: TileId) {
        assert!(
            self.occupant[t as usize].is_none_or(|o| o == e),
            "casa ocupada"
        );
        let occupant = Arc::make_mut(&mut self.occupant);
        match self.pos[e as usize] {
            Some(old) => occupant[old as usize] = None,
            None => {
                let rank = self.pos.iter().flatten().count() as u16;
                Arc::make_mut(&mut self.entities)[e as usize].rank = rank;
            }
        }
        occupant[t as usize] = Some(e);
        Arc::make_mut(&mut self.pos)[e as usize] = Some(t);
    }

    /// `record_public_revealed_card(hero, card)`: a carta de `h` foi revelada em público (virada
    /// para cima na revelação, descartada, mostrada por uma carta ou revelada por um palpite).
    /// Só escreve com `Game::tracks_reveals`; a mesma carta não entra duas vezes.
    #[inline]
    pub fn record_reveal(&mut self, game: &Game, h: u8, card: CardId) {
        if game.tracks_reveals && !self.heroes[h as usize].revealed.contains(&card) {
            self.heroes[h as usize].revealed.push(card);
        }
    }

    /// Emite um evento (o `events=[GameEvent(...)]` de um `StepResult` do Python). O evento só
    /// é montado se alguém coleta; o ensaio só fica sabendo que saiu um.
    #[inline]
    pub fn emit(&mut self, event: impl FnOnce() -> GameEvent) {
        self.events.seen = true;
        if self.live() {
            self.collect(event);
        }
    }

    /// Fora de linha e fria: a montagem do evento não engorda o passo que o emite.
    #[cold]
    #[inline(never)]
    fn collect(&mut self, event: impl FnOnce() -> GameEvent) {
        if let Some(list) = &mut self.events.list {
            list.push(event());
        }
    }

    /// A partida está no ar: alguém coleta os eventos e mostra os pedidos. É a chave
    /// liga/desliga do que só o jogo ao vivo precisa; ligue com `st.events = Events::on()`.
    #[inline]
    pub fn live(&self) -> bool {
        self.events.list.is_some()
    }

    /// Os números do pedido (`Request::context`, `Request::option_info`) são preenchidos. Chave
    /// própria (`Events::numbers`): o jogo ao vivo liga junto com a coleta, o bot liga sozinha.
    #[inline]
    pub fn numbers(&self) -> bool {
        self.events.numbers
    }

    /// Os eventos emitidos desde a última vez, na ordem (o `SessionResult.events` de um comando).
    /// Vazio se ninguém coleta.
    pub fn take_events(&mut self) -> Vec<GameEvent> {
        self.events
            .list
            .as_mut()
            .map(std::mem::take)
            .unwrap_or_default()
    }
}

/// `GameSetup.create_game` (sem relógio; as trapaças ficam desligadas, quem quer liga
/// `Game::cheats_enabled` depois; a moeda sai da semente).
pub fn create_game(
    board: Board,
    all_heroes: &[HeroDef],
    red: &[&str],
    blue: &[&str],
    game_type: GameType,
    seed: u128,
) -> Result<(Game, State), SetupError> {
    let (waves, lives) = game_config(game_type, red.len() + blue.len(), board.lanes.len())?;
    let battle_zones: Vec<ZoneId> = board
        .lanes
        .iter()
        .enumerate()
        .map(|(i, lane)| {
            board
                .starting_battle_zones
                .iter()
                .find(|(l, _)| *l == i)
                .map(|(_, z)| *z)
                .unwrap_or(lane.zones[lane.zones.len() / 2])
        })
        .collect();

    let mut game = Game {
        board,
        cards: Vec::new(),
        effects: Vec::new(),
        heroes: Vec::new(),
        game_type,
        seed,
        starting_lives: lives,
        cheats_enabled: false,
        tracks_turn_discards: false,
        tracks_reveals: false,
        has_stat_auras: false,
        has_action_preventer: false,
        card_index: std::sync::OnceLock::new(),
    };
    let tiles = game.board.tiles.len();
    let mut st = State {
        phase: Phase::Setup,
        round: 1,
        turn: 1,
        tie_breaker: Team::Red,
        lives: [lives; 2],
        waves: vec![waves; game.board.lanes.len()].into(),
        battle_zones: battle_zones.into(),
        next_entity_id: 1,
        entities: std::sync::Arc::new([]),
        pos: std::sync::Arc::new([]),
        occupant: vec![None; tiles].into(),
        heroes: CowList::default(),
        cards: Vec::new(),
        minions: std::sync::Arc::new([Vec::new(), Vec::new()]),
        token_pool: std::sync::Arc::new([]),
        last_turn_positions: std::sync::Arc::new([]),
        stack: Vec::new(),
        ctx: Default::default(),
        request: None,
        pending_inputs: Vec::new(),
        unresolved: Vec::new(),
        current_actor: None,
        acting: None,
        resolution_owner: None,
        active_effects: Vec::new(),
        topology: false,
        multi_piece: false,
        probe_depth: 0,
        heroes_defeated_this_round: Vec::new(),
        markers: [None; 3],
        marker_order: MarkerOrder::default(),
        card_guess: None,
        winner: None,
        individual_winner: None,
        pending_upgrades: Vec::new(),
        upgrade_reveal: None,
        events: Events::default(),
    };

    // As entidades dos heróis (índice da entidade = índice do herói) e, depois delas, as peças de
    // quem tem várias (`create_hero_pieces`): ficam registradas fora do tabuleiro até serem postas.
    let mut hero_defs = Vec::new();
    for name in red.iter().chain(blue) {
        let def = all_heroes
            .iter()
            .find(|h| h.name == *name)
            .ok_or_else(|| SetupError::UnknownHero(name.to_string()))?;
        hero_defs.push(def);
    }
    for hi in 0..hero_defs.len() {
        st.new_entity(EntityKind::Hero(hi as u8));
    }
    let mut hero_pieces: Vec<Vec<EntityId>> = Vec::new();
    for (hi, def) in hero_defs.iter().enumerate() {
        hero_pieces.push(
            (1..=def.piece_supply)
                .map(|n| st.new_piece(hi as u8, n))
                .collect(),
        );
    }

    // Heróis: vermelhos e depois azuis, cada um no primeiro nascimento livre do time.
    let mut hero_states = Vec::new();
    for (team, names) in [(Team::Red, red), (Team::Blue, blue)] {
        let spawns: Vec<TileId> = game
            .board
            .spawn_points
            .iter()
            .filter(|sp| sp.team == team && sp.kind == SpawnKind::Hero)
            .map(|sp| game.board.tile_at(sp.hex).unwrap())
            .collect();
        for name in names {
            let hi = game.heroes.len();
            let def = hero_defs[hi];
            let add = |c: &CardDef, game: &mut Game, st: &mut State| -> CardId {
                game.cards.push(c.clone());
                st.cards.push(CardInst {
                    state: c.state,
                    facedown: c.is_facedown,
                    played_this_round: false,
                    passive_uses_this_turn: 0,
                    initiative_override: 0,
                });
                (game.cards.len() - 1) as CardId
            };
            let start = game.cards.len() as CardId;
            let mut hand = Vec::new();
            for c in &def.deck {
                let id = add(c, &mut game, &mut st);
                if matches!(c.tier, Tier::I | Tier::Untiered) && !c.starts_in_deck {
                    st.cards[id as usize].set_state(CardState::Hand);
                    st.cards[id as usize].facedown = false;
                    hand.push(id);
                } else {
                    st.cards[id as usize].set_state(CardState::Deck);
                }
            }
            let deck = start..game.cards.len() as CardId;
            let ultimate = def
                .ultimate_card
                .as_ref()
                .map(|c| add(c, &mut game, &mut st));
            let s0 = game.cards.len() as CardId;
            for c in &def.spells {
                add(c, &mut game, &mut st);
            }
            let spells = s0..game.cards.len() as CardId;
            game.heroes.push(GameHero {
                id: def.id.clone(),
                name: def.name.clone(),
                title: def.title.clone(),
                team,
                deck,
                ultimate,
                spells,
                pieces: hero_pieces[hi].clone(),
            });
            let entity = hi as EntityId;
            hero_states.push(HeroState {
                entity,
                hand,
                discard: Vec::new(),
                played: Vec::new(),
                current: None,
                gold: 0,
                level: 1,
                items: Vec::new(),
                resolved_turn_count: 0,
                rune_slots: None,
                extra: None,
                pending_second: None,
                planning_done: false,
                turn_discards: Vec::new(),
                revealed: Vec::new(),
                wish_cast_count: 0,
            });
            let spot = spawns
                .iter()
                .copied()
                .find(|t| st.occupant[*t as usize].is_none())
                .or_else(|| {
                    // 8 a 10 jogadores: casa livre vizinha de um nascimento ocupado, na ordem fixa.
                    spawns
                        .iter()
                        .filter(|t| st.occupant[**t as usize].is_some())
                        .find_map(|t| {
                            game.board.neighbors[*t as usize]
                                .iter()
                                .flatten()
                                .copied()
                                .find(|n| {
                                    !game.board.tile(*n).terrain
                                        && st.occupant[*n as usize].is_none()
                                })
                        })
                });
            let spot = spot.ok_or_else(|| SetupError::NoFreeSpawn(name.to_string()))?;
            // O herói de várias peças nunca ocupa o tabuleiro: a peça 1 vai no lugar dele.
            st.place(hero_pieces[hi].first().copied().unwrap_or(entity), spot);
        }
    }
    st.heroes = hero_states.into();
    st.multi_piece = game.heroes.iter().any(|h| !h.pieces.is_empty());

    game.effects = game
        .cards
        .iter()
        .map(|c| crate::effects::info(&c.effect_id))
        .collect::<Result<_, _>>()?;
    // Os feitiços têm registro próprio (`get_for_card`): o do feitiço vale antes do da carta.
    for gh in &game.heroes {
        for c in gh.spells.clone() {
            game.effects[c as usize] =
                crate::effects::spell_info(&game.cards[c as usize].effect_id)?;
        }
    }
    game.tracks_turn_discards = game
        .cards
        .iter()
        .any(|c| matches!(c.effect_id.as_str(), "time_capsule" | "future_proof"));
    game.has_stat_auras = game
        .effects
        .iter()
        .flatten()
        .any(|e| !e.stat_auras.is_empty());
    game.has_action_preventer = game.effects.iter().flatten().any(|e| e.prevents_action);

    // A Turret da Trinkets: logo depois dos heróis, fora do tabuleiro até a primeira colocação.
    if game.has_turret() {
        st.new_entity(EntityKind::Turret);
    }

    // Fichas, na ordem dos tipos; as 4 minas ganham números juntas, com os tipos embaralhados.
    let mut token_pool = vec![Vec::new(); TOKEN_SUPPLY.len()];
    for (ti, (tt, supply, _)) in TOKEN_SUPPLY.iter().enumerate() {
        match tt {
            TokenType::MineDud => {}
            TokenType::MineBlast => {
                let mut types = vec![TokenType::MineBlast; *supply as usize];
                types.extend(std::iter::repeat_n(
                    TokenType::MineDud,
                    TOKEN_SUPPLY[ti + 1].1 as usize,
                ));
                PyRandom::from_text(&format!("goa2:mine-supply:{seed}")).shuffle(&mut types);
                for t in types {
                    let e = st.new_entity(EntityKind::Token(t));
                    token_pool[t as usize].push(e);
                }
            }
            _ => {
                for _ in 0..*supply {
                    let e = st.new_entity(EntityKind::Token(*tt));
                    token_pool[ti].push(e);
                }
            }
        }
    }

    st.token_pool = token_pool.into();

    // Lacaios iniciais na zona de batalha de cada faixa, na ordem do conjunto do Python.
    let mut minions = [Vec::new(), Vec::new()];
    for lane in 0..game.board.lanes.len() {
        let zone = &game.board.zones[st.battle_zones[lane] as usize];
        for &t in &zone.py_order {
            // `Board.get_spawn_point` devolve o primeiro nascimento da lista naquela casa.
            let hex = game.board.tile(t).hex;
            let Some(sp) = game.board.spawn_points.iter().find(|sp| sp.hex == hex) else {
                continue;
            };
            if let SpawnKind::Minion(kind) = sp.kind {
                let e = st.new_entity(EntityKind::Minion {
                    team: sp.team,
                    kind,
                    lane: lane as u8,
                });
                minions[sp.team.index()].push(e);
                st.place(e, t);
            }
        }
    }
    st.minions = std::sync::Arc::new(minions);

    st.tie_breaker = PyRandom::from_int(seed).choice(&[Team::Red, Team::Blue]);
    st.last_turn_positions = st.pos.clone();
    st.phase = Phase::Planning;
    Ok((game, st))
}

/// O resumo do estado que o gravador do Python escreve (`trace_games.py: digest`).
pub fn digest(game: &Game, st: &State) -> Value {
    let card = |c: CardId| game.cards[c as usize].id.clone();
    let sorted = |v: &[CardId]| {
        let mut ids: Vec<String> = v.iter().map(|c| card(*c)).collect();
        ids.sort();
        ids
    };
    let mut heroes = serde_json::Map::new();
    for (gh, h) in game.heroes.iter().zip(&st.heroes) {
        // O Python ordena os pares (`StatType` é texto): por nome, não pela ordem do enum.
        let mut items = h.items.clone();
        items.sort_by_key(|(s, _)| s.name());
        let mut hero = json!({
            "hand": sorted(&h.hand),
            "discard": sorted(&h.discard),
            "played": h.played.iter().map(|c| c.map(card)).collect::<Vec<_>>(),
            "current": h.current.map(card),
            "gold": h.gold,
            "level": h.level,
            "items": items.iter().map(|(s, v)| (s.name().to_string(), json!(v))).collect::<serde_json::Map<_, _>>(),
        });
        // Só com runas postas (o Snorri): o resumo dos outros heróis não muda.
        if let Some(slots) = h.rune_slots {
            hero["rune_slots"] = json!(slots.map(|r| r.name()));
        }
        // Só o herói com feitiços (o Gydion): o livro, os lançados e a conta do Wish.
        if !gh.spells.is_empty() {
            let in_state = |s: CardState| {
                let mut ids: Vec<String> = gh
                    .spells
                    .clone()
                    .filter(|&c| st.cards[c as usize].state == s)
                    .map(card)
                    .collect();
                ids.sort();
                ids
            };
            hero["spellbook"] = json!(in_state(CardState::Spellbook));
            hero["cast_spells"] = json!(in_state(CardState::OutsideSpellbook));
            hero["wish_cast_count"] = json!(h.wish_cast_count);
        }
        heroes.insert(gh.id.clone(), hero);
    }
    let mut loc: Vec<(String, i8, i8)> = st
        .entities
        .iter()
        .zip(st.pos.iter())
        .filter_map(|(e, p)| {
            p.map(|t| {
                (
                    game.entity_py_id(e),
                    game.board.tile(t).hex.q,
                    game.board.tile(t).hex.r,
                )
            })
        })
        .collect();
    loc.sort();
    let lanes = &game.board.lanes;
    json!({
        "phase": st.phase.name(),
        "round": st.round,
        "turn": st.turn,
        "loc": loc.iter().map(|(e, q, r)| json!([e, q, r])).collect::<Vec<_>>(),
        "heroes": heroes,
        "lives": {"RED": st.lives[0], "BLUE": st.lives[1]},
        "wave": lanes.iter().zip(st.waves.iter()).map(|(l, w)| (l.id.clone(), json!(w))).collect::<serde_json::Map<_, _>>(),
        "bz": lanes.iter().zip(st.battle_zones.iter())
            .map(|(l, z)| (l.id.clone(), json!(game.board.zones[*z as usize].id))).collect::<serde_json::Map<_, _>>(),
        "tie": st.tie_breaker.name(),
    })
}
