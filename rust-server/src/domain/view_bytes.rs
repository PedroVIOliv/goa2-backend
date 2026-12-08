//! A visão por jogador em pedaços de bytes (F3): o que o servidor manda a cada `STATE_UPDATE`,
//! com os **mesmos bytes** de `serde_json::to_string(&view::build_live(..))`, sem montar e
//! serializar a árvore de `Value` inteira a cada destinatário.
//!
//! O tabuleiro (`board.tiles` e `board.zones`, 80% dos bytes) é igual para todos e quase nunca
//! muda; cada herói tem só duas formas (a do dono e a dos outros) e só muda quando o estado dele
//! muda. Então:
//!
//! - o **molde do tabuleiro** é feito uma vez por mapa (o texto de `board` com `null` em cada
//!   `occupant_id`, e onde fica cada `null`); montar o tabuleiro de um estado é copiar o molde e
//!   preencher os furos de quem está em alguma casa;
//! - o **tabuleiro montado** fica guardado enquanto `st.occupant` e a ordem do tabuleiro
//!   (`st.board_order()`, que decide `entity_locations`) não mudam;
//! - cada **herói** fica guardado nas duas formas, pela chave de tudo o que a visão dele lê
//!   (`hero_key`): quando a chave muda, as duas formas são refeitas na hora de usar;
//! - o resto da visão (fase, efeitos, marcadores, fichas...) é pequeno e é montado **uma vez por
//!   envio**, não uma vez por destinatário; só o que depende de quem olha (`unresolved_cards`,
//!   `tokens`, `starting_position`) sai por destinatário.
//!
//! A mensagem de um destinatário é a concatenação dos pedaços (`ViewParts::write`).
//!
//! **Onde mora.** O `ViewCache` é do servidor, por partida (`Live`), e não do `State`: o treino
//! nunca o cria e não paga nada, nem um byte. Sem destinatário nenhum ele não guarda nada
//! (`clear`). Teto: o tabuleiro montado (~70 KB), as duas formas de cada herói (~7 KB cada) e um
//! molde por mapa embutido, dividido entre as partidas (`MOLDS`, no máximo 8, 70 KB cada).
//!
//! **A armadilha.** Um pedaço guardado só vale se a chave dele cobre tudo o que o `Value`
//! correspondente lê do estado. Se `view::hero_view` passar a ler algo novo, `hero_key` precisa
//! ler o mesmo, ou a visão fica velha sem erro nenhum; `tests/view_bytes.rs` confere os bytes
//! contra `view::build_live` a cada decisão de partidas aleatórias.

use crate::domain::board::Team;
use crate::domain::state::{CardId, EntityId, Game, Phase, State};
use crate::domain::view::{self, Viewer};
use crate::engine::phases::planning_open_for_second_card;
use crate::engine::rules::card_is_active;
use crate::engine::starting_positions::{self, SwapRequest};
use serde::Serialize;
use serde_json::{Map, Value};
use std::io;
use std::sync::{Arc, Mutex, PoisonError};

/// `serde_json::to_writer` em cima de um `String`: o que o serde escreve é sempre texto válido
/// (cada trecho vem de um `str`), então a conferência de UTF-8 de cada escrita só custa o
/// trecho.
struct Text<'a>(&'a mut String);

impl io::Write for Text<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let text =
            std::str::from_utf8(buf).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        self.0.push_str(text);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Acrescenta o JSON de `value` (compacto, como `serde_json::to_string`) ao fim de `out`, sem
/// um texto intermediário. Um `Value` não falha ao virar texto (as chaves são sempre texto).
pub fn json_into<T: Serialize + ?Sized>(out: &mut String, value: &T) {
    let _ = serde_json::to_writer(Text(out), value);
}

/// O JSON de um texto de id (`"minion_3"`): sem aspas ou barras para escapar, é só o texto entre
/// aspas; qualquer outro vai pelo serde.
fn push_id(out: &mut String, id: &str) {
    if id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        out.push('"');
        out.push_str(id);
        out.push('"');
    } else {
        json_into(out, id);
    }
}

// ---- O molde do tabuleiro ----------------------------------------------------------------------

/// O tabuleiro de um mapa, pronto para receber quem está em cada casa.
struct Mold {
    /// `{"map":…,"tiles":{…},"zones":{…},"entity_locations":`: o tabuleiro até as posições, com
    /// `null` em todo `occupant_id`.
    prefix: String,
    /// Onde começa o `null` do `occupant_id` de cada casa, na ordem de `Board::py_order`.
    holes: Vec<u32>,
    zones: usize,
}

const HOLE_KEY: &str = "\"occupant_id\":null";
const LOCATIONS_TAIL: &str = "null}";

impl Mold {
    fn build(game: &Game) -> Option<Mold> {
        let b = &game.board;
        let mut tiles = Map::with_capacity(b.tiles.len());
        for &t in &b.py_order {
            let (key, tile) = view::tile_entry(game, t, None);
            tiles.insert(key, tile);
        }
        let mut board = Map::with_capacity(4);
        board.insert("map".into(), Value::from(b.map_id.as_str()));
        board.insert("tiles".into(), Value::Object(tiles));
        board.insert("zones".into(), Value::Object(view::zones(game)));
        board.insert("entity_locations".into(), Value::Null);
        let mut prefix = serde_json::to_string(&Value::Object(board)).ok()?;
        prefix.truncate(prefix.strip_suffix(LOCATIONS_TAIL)?.len());
        let holes: Vec<u32> = prefix
            .match_indices(HOLE_KEY)
            .map(|(at, _)| u32::try_from(at + HOLE_KEY.len() - 4).ok())
            .collect::<Option<_>>()?;
        (holes.len() == b.py_order.len()).then_some(Mold {
            prefix,
            holes,
            zones: b.zones.len(),
        })
    }

    /// O molde é deste tabuleiro (o mesmo nome de mapa com o mesmo tamanho).
    fn fits(&self, game: &Game) -> bool {
        self.holes.len() == game.board.py_order.len() && self.zones == game.board.zones.len()
    }

    /// `board` do estado `st`: o molde com os furos preenchidos e as posições de cada unidade.
    fn assemble(&self, game: &Game, st: &State, out: &mut String) {
        let mut at = 0;
        for (k, &t) in game.board.py_order.iter().enumerate() {
            let Some(e) = st.occupant[t as usize] else {
                continue;
            };
            let hole = self.holes[k] as usize;
            out.push_str(&self.prefix[at..hole]);
            push_id(out, &game.entity_py_id(&st.entities[e as usize]));
            at = hole + "null".len();
        }
        out.push_str(&self.prefix[at..]);
        json_into(out, &view::entity_locations(game, st));
        out.push('}');
    }
}

/// Os moldes dos mapas embutidos, um por mapa, divididos entre as partidas. O teto é o número de
/// mapas embutidos (6); um tabuleiro de outro lugar (os testes) tem o molde só da partida dele.
static MOLDS: Mutex<Vec<(String, Arc<Mold>)>> = Mutex::new(Vec::new());
const MAX_MOLDS: usize = 8;

fn mold_for(game: &Game) -> Option<Arc<Mold>> {
    let id = &game.board.map_id;
    let mut molds = MOLDS.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, mold)) = molds.iter().find(|(k, _)| k == id)
        && mold.fits(game)
    {
        return Some(Arc::clone(mold));
    }
    let mold = Arc::new(Mold::build(game)?);
    if molds.len() < MAX_MOLDS && !molds.iter().any(|(k, _)| k == id) {
        molds.push((id.clone(), Arc::clone(&mold)));
    }
    Some(mold)
}

// ---- A chave de cada herói ---------------------------------------------------------------------

fn opt(c: Option<CardId>) -> u32 {
    c.map_or(0, |c| u32::from(c) + 1)
}

fn push_items(key: &mut Vec<u32>, items: &[(crate::data::Stat, i8)]) {
    key.push(items.len() as u32);
    for (stat, value) in items {
        key.push(*stat as u32);
        key.push(i32::from(*value) as u32);
    }
}

/// O que uma carta mostra e que muda: o estado, se está virada, a iniciativa trocada e se tem
/// efeito ativo (`view::card_view`).
fn push_card(key: &mut Vec<u32>, game: &Game, st: &State, c: CardId) {
    let Some(inst) = st.cards.get(c as usize) else {
        return;
    };
    let active = game.cards.get(c as usize).is_some() && card_is_active(game, st, c);
    key.push(
        (inst.state as u32)
            | (u32::from(inst.facedown) << 4)
            | (u32::from(active) << 5)
            | (u32::from(inst.initiative_override) << 8),
    );
}

/// Tudo o que `view::hero_view` lê do estado, em números: dois estados com a mesma chave dão a
/// mesma visão do herói, para o dono e para quem não é. As cartas do herói (o baralho, a
/// ultimate, os feitiços) entram sempre; as que estão na mão, no descarte, jogadas, na vez ou
/// na segunda vaga entram pelo id e de novo pelo que mostram.
fn hero_key(game: &Game, st: &State, h: u8, key: &mut Vec<u32>) {
    let hs = &st.heroes[h as usize];
    let g = &game.heroes[h as usize];
    let pending = st.pending_inputs.iter().find(|(x, _)| *x == h);
    key.clear();
    key.extend([
        u32::from(hs.level),
        u32::from(hs.gold),
        u32::from(hs.wish_cast_count),
        u32::from(st.phase == Phase::Planning),
        u32::from(planning_open_for_second_card(game, st, h)),
        u32::from(pending.is_some()),
        opt(pending.and_then(|p| p.1)),
        opt(hs.current),
        opt(hs.extra),
        opt(hs.pending_second),
    ]);
    match hs.rune_slots {
        Some(runes) => {
            key.push(1);
            key.extend(runes.iter().map(|&r| r as u32));
        }
        None => key.push(0),
    }
    push_items(key, &hs.items);
    match st
        .upgrade_reveal
        .as_ref()
        .and_then(|r| r.0.iter().find(|(x, _)| *x == h))
    {
        Some((_, items)) => {
            key.push(1);
            push_items(key, items);
        }
        None => key.push(0),
    }
    key.push(hs.hand.len() as u32);
    key.extend(hs.hand.iter().map(|&c| u32::from(c)));
    key.push(hs.discard.len() as u32);
    key.extend(hs.discard.iter().map(|&c| u32::from(c)));
    key.push(hs.played.len() as u32);
    key.extend(hs.played.iter().map(|&c| opt(c)));
    for c in g.deck.clone().chain(g.ultimate).chain(g.spells.clone()) {
        push_card(key, game, st, c);
    }
    let shown = hs
        .hand
        .iter()
        .chain(&hs.discard)
        .copied()
        .chain(hs.played.iter().flatten().copied())
        .chain(hs.current)
        .chain(hs.extra)
        .chain(hs.pending_second)
        .chain(pending.and_then(|p| p.1));
    for c in shown {
        push_card(key, game, st, c);
    }
}

// ---- O que a partida guarda --------------------------------------------------------------------

/// O tabuleiro montado e do que ele depende.
struct BoardSlot {
    occupant: Arc<[Option<EntityId>]>,
    order: Vec<EntityId>,
    text: Arc<str>,
}

/// Um herói nas duas formas, com a chave do estado de que elas saíram.
#[derive(Default)]
struct HeroSlot {
    key: Vec<u32>,
    own: Option<Arc<str>>,
    other: Option<Arc<str>>,
}

/// Os pedaços guardados de uma partida (ver o início do arquivo). Nasce vazio e não custa nada
/// até o primeiro envio.
#[derive(Default)]
pub struct ViewCache {
    mold: Option<Arc<Mold>>,
    board: Option<BoardSlot>,
    heroes: Vec<HeroSlot>,
    scratch: Vec<u32>,
}

impl ViewCache {
    pub fn new() -> ViewCache {
        ViewCache::default()
    }

    /// Solta tudo o que guarda (a partida ficou sem ninguém, ou foi refeita).
    pub fn clear(&mut self) {
        *self = ViewCache::default();
    }

    /// O tabuleiro de `st`, montado só se `st.occupant` ou a ordem do tabuleiro mudaram.
    fn board_text(&mut self, game: &Game, st: &State) -> Arc<str> {
        let order = st.board_order();
        if let Some(slot) = &self.board
            && slot.occupant == st.occupant
            && slot.order == order
        {
            return Arc::clone(&slot.text);
        }
        if self.mold.as_ref().is_none_or(|m| !m.fits(game)) {
            self.mold = mold_for(game);
        }
        let mut out = String::new();
        match &self.mold {
            Some(mold) => {
                out.reserve(mold.prefix.len() + 2048);
                mold.assemble(game, st, &mut out);
            }
            None => json_into(&mut out, &view::board(game, st)),
        }
        let text: Arc<str> = Arc::from(out);
        self.board = Some(BoardSlot {
            occupant: Arc::clone(&st.occupant),
            order,
            text: Arc::clone(&text),
        });
        text
    }

    /// Põe em dia a chave de cada herói: o que mudou perde as duas formas guardadas.
    fn refresh_heroes(&mut self, game: &Game, st: &State) {
        self.heroes
            .resize_with(game.heroes.len(), HeroSlot::default);
        for h in 0..game.heroes.len() {
            hero_key(game, st, h as u8, &mut self.scratch);
            let slot = &mut self.heroes[h];
            if slot.key != self.scratch {
                std::mem::swap(&mut slot.key, &mut self.scratch);
                slot.own = None;
                slot.other = None;
            }
        }
    }

    /// O herói `h` como o dono (`own`) ou os outros o veem, feito só se ainda não está guardado.
    fn hero_text(&mut self, game: &Game, st: &State, h: u8, own: bool) -> Arc<str> {
        let slot = &mut self.heroes[h as usize];
        let version = if own { &mut slot.own } else { &mut slot.other };
        if let Some(text) = version {
            return Arc::clone(text);
        }
        let mut out = String::new();
        json_into(&mut out, &view::hero_view(game, st, h, own));
        let text: Arc<str> = Arc::from(out);
        *version = Some(Arc::clone(&text));
        text
    }

    /// Os pedaços de um envio do estado `st` aos destinatários `wanted`: tudo o que é igual para
    /// todos, montado uma vez, e o tabuleiro e os heróis guardados (refeitos se mudaram).
    /// `time_control` e `clock` moram fora do `State` e vêm do servidor.
    pub fn parts(
        &mut self,
        game: &Game,
        st: &State,
        wanted: &[Viewer],
        time_control: &Value,
        clock: &Value,
    ) -> ViewParts {
        self.refresh_heroes(game, st);
        let board = self.board_text(game, st);
        let mut own = Vec::with_capacity(game.heroes.len());
        let mut other = Vec::with_capacity(game.heroes.len());
        for h in 0..game.heroes.len() as u8 {
            let is_me = |v: &Viewer| *v == Viewer::Hero(h);
            own.push(
                wanted
                    .iter()
                    .any(is_me)
                    .then(|| self.hero_text(game, st, h, true)),
            );
            other.push(
                wanted
                    .iter()
                    .any(|v| !is_me(v))
                    .then(|| self.hero_text(game, st, h, false)),
            );
        }
        ViewParts::new(game, st, board, own, other, time_control, clock)
    }
}

// ---- Os pedaços de um envio --------------------------------------------------------------------

/// Um objeto sem a chave de fechamento, para continuar escrevendo nele: `{"a":1}` vira `{"a":1`.
fn open_object(map: Map<String, Value>) -> String {
    let mut text = String::new();
    json_into(&mut text, &Value::Object(map));
    text.pop();
    text
}

/// A visão de um envio: os textos iguais para todos, prontos, e os guardados. `write` monta a
/// de cada destinatário.
pub struct ViewParts {
    /// `{"phase":…,"unresolved_hero_ids":[…],"unresolved_cards":` (o valor vai por destinatário).
    head: String,
    /// `,"active_zone_id":…,"tie_breaker_team":"…","teams":{"RED":`.
    mid: String,
    /// Por time: `{"color":…,"starting_life_counters":…,"heroes":[` e `],"minions":[…]}`, e quais
    /// heróis (índices) entram entre os dois.
    teams: [TeamParts; 2],
    /// `},"board":` (o tabuleiro guardado vai depois).
    board: Arc<str>,
    /// `,"effects":…,"markers":…,"tokens":` (as fichas vão por destinatário).
    after_board: String,
    /// `,"board_entities":…,"hero_pieces":…,"card_guess":…,"card_reveal":null,"starting_position":`
    /// (a posição inicial vai por destinatário).
    after_tokens: String,
    /// `,"time_control":…,"clock":…}`.
    tail: String,
    /// Cada herói como o dono vê e como os outros veem, só o que algum destinatário pediu.
    own: Vec<Option<Arc<str>>>,
    other: Vec<Option<Arc<str>>>,
    /// O que o servidor pôs no fim, para o `Viewer::All` (que nunca é destinatário).
    time_control: Value,
    clock: Value,
}

struct TeamParts {
    head: String,
    heroes: Vec<u8>,
    tail: String,
}

impl ViewParts {
    fn new(
        game: &Game,
        st: &State,
        board: Arc<str>,
        own: Vec<Option<Arc<str>>>,
        other: Vec<Option<Arc<str>>>,
        time_control: &Value,
        clock: &Value,
    ) -> ViewParts {
        let mut head = open_object(view::head_fields(game, st));
        head.push_str(",\"unresolved_cards\":");

        let mut mid = open_object(view::mid_fields(game, st));
        mid.replace_range(0..1, ",");
        mid.push_str(",\"teams\":{\"");
        mid.push_str(Team::Red.name());
        mid.push_str("\":");

        let team = |team: Team| {
            let mut head = open_object(view::team_head(game, st, team));
            head.push_str(",\"heroes\":[");
            let mut tail = String::from("],\"minions\":");
            json_into(&mut tail, &view::team_minions(game, st, team));
            tail.push('}');
            TeamParts {
                head,
                heroes: (0..game.heroes.len() as u8)
                    .filter(|&h| game.heroes[h as usize].team == team)
                    .collect(),
                tail,
            }
        };

        let mut after_board = String::from(",\"effects\":");
        json_into(&mut after_board, &view::effects(game, st));
        after_board.push_str(",\"markers\":");
        json_into(&mut after_board, &view::markers(game, st));
        after_board.push_str(",\"tokens\":");

        let mut after_tokens = String::from(",\"board_entities\":");
        json_into(&mut after_tokens, &view::board_entities(game, st));
        after_tokens.push_str(",\"hero_pieces\":");
        json_into(&mut after_tokens, &view::hero_pieces(game, st));
        after_tokens.push_str(",\"card_guess\":");
        json_into(&mut after_tokens, &view::card_guess(game, st));
        after_tokens.push_str(",\"card_reveal\":null,\"starting_position\":");

        let mut tail = String::from(",\"time_control\":");
        json_into(&mut tail, time_control);
        tail.push_str(",\"clock\":");
        json_into(&mut tail, clock);
        tail.push('}');

        ViewParts {
            head,
            mid,
            teams: [team(Team::Red), team(Team::Blue)],
            board,
            after_board,
            after_tokens,
            tail,
            own,
            other,
            time_control: time_control.clone(),
            clock: clock.clone(),
        }
    }

    /// Quantos bytes a visão de um destinatário tem, mais ou menos (para reservar o texto).
    pub fn size_hint(&self) -> usize {
        let heroes = self
            .other
            .iter()
            .chain(&self.own)
            .flatten()
            .map(|t| t.len())
            .sum::<usize>()
            / 2;
        self.head.len()
            + self.mid.len()
            + self.after_board.len()
            + self.after_tokens.len()
            + self.tail.len()
            + self.board.len()
            + heroes
            + 4096
    }

    /// Acrescenta a visão do destinatário `viewer` a `out`: o mesmo texto de
    /// `serde_json::to_string(&view::build_live(game, st, viewer, requests))` (com `time_control` e
    /// `clock` do servidor). `game` e `st` são os do envio.
    pub fn write(
        &self,
        game: &Game,
        st: &State,
        viewer: Viewer,
        requests: &[SwapRequest],
        out: &mut String,
    ) {
        if viewer == Viewer::All {
            // Nunca é destinatário: pelo caminho de `Value`, só com o fim do servidor.
            let mut view = view::build_live(game, st, viewer, requests);
            if let Some(fields) = view.as_object_mut() {
                fields.insert("time_control".into(), self.time_control.clone());
                fields.insert("clock".into(), self.clock.clone());
            }
            json_into(out, &view);
            return;
        }
        out.push_str(&self.head);
        let unresolved = view::unresolved_cards(game, st, viewer);
        json_into(out, &unresolved);
        out.push_str(&self.mid);
        for (i, team) in self.teams.iter().enumerate() {
            if i > 0 {
                out.push_str(",\"");
                out.push_str(Team::Blue.name());
                out.push_str("\":");
            }
            out.push_str(&team.head);
            for (n, &h) in team.heroes.iter().enumerate() {
                if n > 0 {
                    out.push(',');
                }
                self.hero(game, st, viewer, h, out);
            }
            out.push_str(&team.tail);
        }
        out.push_str("},\"board\":");
        out.push_str(&self.board);
        out.push_str(&self.after_board);
        json_into(out, &view::tokens(game, st, viewer));
        out.push_str(&self.after_tokens);
        let position = match viewer {
            Viewer::Hero(h) => starting_positions::position_view(game, st, h, requests),
            _ => None,
        };
        json_into(out, &position);
        out.push_str(&self.tail);
    }

    /// O herói `h` para `viewer`: o guardado, ou feito na hora se ninguém o pediu (um destinatário
    /// que `parts` não viu).
    fn hero(&self, game: &Game, st: &State, viewer: Viewer, h: u8, out: &mut String) {
        let own = viewer == Viewer::Hero(h);
        let kept = if own { &self.own } else { &self.other };
        match kept.get(h as usize).and_then(Option::as_ref) {
            Some(text) => out.push_str(text),
            None => json_into(out, &view::hero_view(game, st, h, own)),
        }
    }
}
