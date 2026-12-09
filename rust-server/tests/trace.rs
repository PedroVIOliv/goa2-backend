//! Conferência de regras e do contrato pelas partidas gravadas do Python
//! (`tools/conferencia/trace_games.py`).
//!
//! Cada partida é refeita decisão a decisão, com as mesmas escolhas. Em cada decisão compara:
//! - as regras: o resumo do estado e o que foi oferecido (tipo, quem responde, pode pular e o
//!   conjunto das opções). Diferença é falha;
//! - o contrato: os eventos emitidos desde a decisão anterior (completos e na ordem) e o pedido
//!   inteiro como o frontend o recebe (texto, campos e as opções na ordem do Python). Diferença
//!   é falha quando todos os heróis da partida estão prontos (`effects::hero_is_ready`); senão
//!   entra no relatório.
//!
//! - a visão por jogador: quando a decisão gravada tem `vh`, monta a mensagem de cada destinatário
//!   (cada herói e o espectador: `view`, `input_request`, `awaiting_input`, `events`) e compara
//!   o CRC-32 dos bytes. O canônico (chaves ordenadas) diferente é falha; o cru (a ordem das
//!   chaves) diferente com o canônico igual entra no relatório e passa a falhar quando a
//!   conferência bater inteira (`RAW_VIEW_STRICT`). Decisão sem `vh` não compara a visão. Com
//!   `VIEW_DUMP=pasta` o teste escreve a mensagem do Rust (`rust-<n>-<destinatário>.json`, chaves
//!   ordenadas) da primeira decisão que diferir, para um `diff` contra `dump_view.py`.
//!
//! Trecho ainda não portado encerra aquela partida sem falhar e entra no relatório: é a
//! fronteira da construção.
//!
//! Além do replay desde o começo, cada ponto de retomada gravado (começo de turno, fim do
//! turno 4) é carregado (`goa2::engine::snapshot`) e refeito até o ponto seguinte: assim um efeito
//! não portado na rodada 1 não esconde o resto da partida.
//!
//! As partidas são lidas por uma fila e refeitas em paralelo (uma por fio, no máximo 8): só
//! as que estão em andamento ficam na memória (~130 MB cada; `TRACE_JOBS=n` limita), e o relatório
//! sai na ordem dos arquivos.

use flate2::Crc;
use goa2::data::{CardState, HeroDef, Stat};
use goa2::domain::board::{Board, Hex};
use goa2::domain::state::{CardId, EntityId, Game, GameType, Phase, State, create_game, digest};
use goa2::domain::view::{self, Pieces, Viewer};
use goa2::domain::visibility;
use goa2::domain::wire::{Events, event_json, request_json, selection_json};
use goa2::engine::{Choice, Player, ReqKind, Sel, process_stack, submit_input};
use serde_json::{Map, Value, json};
use std::io::{BufRead, BufReader};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Mutex, Once};

/// O CRC cru (a ordem das chaves) diferente com o canônico igual é falha, não só relatório.
/// Virou `true` quando Arien × Brogan bateu inteiro (07/12): a ordem das chaves é conferida.
const RAW_VIEW_STRICT: bool = true;

/// As partidas gravadas, uma por vez: (arquivo, partida). Com `TRACE=rowenna` no ambiente, só
/// os arquivos com esse texto no nome: é o ciclo de quem porta um herói. `TRACE_DIR=pasta` lê
/// outra pasta (as candidatas de `gravar_cobertura.py --salvar-todas`), para caçar divergência.
fn traces() -> impl Iterator<Item = (String, Value)> {
    let only = std::env::var("TRACE").unwrap_or_default();
    let dir = std::env::var("TRACE_DIR").unwrap_or_else(|_| "tests/fixtures/traces".into());
    let mut paths: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.file_name().unwrap().to_string_lossy().contains(&only))
        .collect();
    paths.sort();
    paths.into_iter().flat_map(|path| {
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        let file = std::fs::File::open(&path).unwrap();
        BufReader::new(flate2::read::GzDecoder::new(file))
            .lines()
            .map(move |line| (name.clone(), serde_json::from_str(&line.unwrap()).unwrap()))
    })
}

fn new_game(heroes: &[HeroDef], head: &Value) -> (Game, State) {
    let names = |k: &str| -> Vec<String> {
        head[k]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().into())
            .collect()
    };
    let (red, blue) = (names("red"), names("blue"));
    let board = Board::builtin(head["map"].as_str().unwrap()).unwrap();
    let game_type = if head["game_type"] == "QUICK" {
        GameType::Quick
    } else {
        GameType::Long
    };
    create_game(
        board,
        heroes,
        &red.iter().map(String::as_str).collect::<Vec<_>>(),
        &blue.iter().map(String::as_str).collect::<Vec<_>>(),
        game_type,
        head["seed"].as_u64().unwrap() as u128,
    )
    .unwrap()
}

fn canon(v: &Value) -> String {
    let mut out = Vec::new();
    canon_into(v, &mut out);
    String::from_utf8(out).expect("JSON é UTF-8")
}

/// Igual ao json.dumps(sort_keys=True, separators=(",", ":"), ensure_ascii=False) do gravador.
fn canon_into(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<(&String, &Value)> = m.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            out.push(b'{');
            for (i, (k, v)) in entries.into_iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                serde_json::to_writer(&mut *out, k).expect("escrever em Vec");
                out.push(b':');
                canon_into(v, out);
            }
            out.push(b'}');
        }
        Value::Array(a) => {
            out.push(b'[');
            for (i, v) in a.iter().enumerate() {
                if i > 0 {
                    out.push(b',');
                }
                canon_into(v, out);
            }
            out.push(b']');
        }
        _ => serde_json::to_writer(&mut *out, v).expect("escrever em Vec"),
    }
}

/// `v` com as chaves ordenadas em todos os níveis (para escrever o arquivo de `diff`).
fn sorted(v: &Value) -> Value {
    match v {
        Value::Object(m) => {
            let mut entries: Vec<(&String, &Value)> = m.iter().collect();
            entries.sort_unstable_by(|a, b| a.0.cmp(b.0));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(k, v)| (k.clone(), sorted(v)))
                    .collect::<Map<_, _>>(),
            )
        }
        Value::Array(a) => Value::Array(a.iter().map(sorted).collect()),
        _ => v.clone(),
    }
}

/// O primeiro lugar em que dois JSON diferem (caminho e os dois valores), para a mensagem.
fn first_diff(a: &Value, b: &Value, path: &str) -> Option<String> {
    let short = |v: &Value| v.to_string().chars().take(300).collect::<String>();
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, v) in x {
                match y.get(k) {
                    None => return Some(format!("{path}/{k}: só no rust: {}", short(v))),
                    Some(w) => {
                        if let Some(d) = first_diff(v, w, &format!("{path}/{k}")) {
                            return Some(d);
                        }
                    }
                }
            }
            y.keys()
                .find(|k| !x.contains_key(*k))
                .map(|k| format!("{path}/{k}: só no python: {}", short(&y[k])))
        }
        (Value::Array(x), Value::Array(y)) => {
            for (i, (v, w)) in x.iter().zip(y).enumerate() {
                if let Some(d) = first_diff(v, w, &format!("{path}[{i}]")) {
                    return Some(d);
                }
            }
            (x.len() != y.len())
                .then(|| format!("{path}: {} itens no rust, {} no python", x.len(), y.len()))
        }
        _ if a == b => None,
        _ => Some(format!("{path}: rust {} × python {}", short(a), short(b))),
    }
}

/// A mensagem de um destinatário, como o servidor a monta (`view`, o pedido que ele pode ver, quem
/// é esperado e os eventos já filtrados); `pieces` diz de onde vêm o tabuleiro e os heróis.
fn message(
    game: &Game,
    st: &State,
    viewer: Viewer,
    request: Option<&Value>,
    events: &[Value],
    pieces: &mut dyn Pieces,
) -> Value {
    let mut m = Map::new();
    m.insert("view".into(), view::build_with(game, st, viewer, pieces));
    if let Some(mine) = request.and_then(|r| visibility::request_for(game, st, r, viewer)) {
        m.insert("input_request".into(), mine);
    }
    m.insert(
        "awaiting_input".into(),
        json!(visibility::awaiting(game, st)),
    );
    if !events.is_empty() {
        m.insert(
            "events".into(),
            Value::Array(visibility::events_for(game, st, events, viewer)),
        );
    }
    Value::Object(m)
}

/// Roda a pilha até a próxima decisão (pedido em aberto ou planejamento).
fn advance(game: &Game, st: &mut State) -> Result<(), String> {
    while st.phase != Phase::Planning && st.request.is_none() && st.phase != Phase::GameOver {
        if st.stack.is_empty() {
            return Err("pilha vazia sem decisão".into());
        }
        process_stack(game, st);
    }
    Ok(())
}

fn panic_message(panic: Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| panic.downcast_ref::<&str>().map(|s| s.to_string()))
        .unwrap_or_default()
}

/// O pânico de "não portado" é o fim esperado de um trecho: não suja a saída.
fn quiet_not_ported() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let msg = info
                .payload()
                .downcast_ref::<String>()
                .map(String::as_str)
                .unwrap_or("");
            if !msg.starts_with("não portado") {
                default(info);
            }
        }));
    });
}

/// Uma parte da visão já serializada: dela só interessa o CRC (cru e canônico), que se junta aos
/// das outras partes com `Crc::combine`.
struct PieceCrc {
    raw: Crc,
    canon: Crc,
}

fn piece_crc(v: &Value) -> PieceCrc {
    let mut raw = Crc::new();
    raw.update(&serde_json::to_vec(v).expect("serializar"));
    let mut bytes = Vec::new();
    canon_into(v, &mut bytes);
    let mut canon = Crc::new();
    canon.update(&bytes);
    PieceCrc { raw, canon }
}

/// Do que o tabuleiro depende além do que não muda: quem está em cada casa e a ordem de
/// `entity_locations`.
type BoardKey = (Vec<Option<EntityId>>, Vec<EntityId>);

/// Do que a visão de um herói depende (`view::hero_view`): o estado dele, o das cartas dele, quais
/// têm efeito ativo, as runas e os itens de antes da fase de upgrades.
#[derive(PartialEq)]
struct HeroKey {
    hand: Vec<CardId>,
    discard: Vec<CardId>,
    played: Vec<Option<CardId>>,
    current: Option<CardId>,
    /// A segunda carta (Emmitt): a revelada, a confirmada no planejamento e a primeira do par, e
    /// se o herói ainda pode jogar a segunda.
    extra: (Option<CardId>, Option<CardId>, Option<CardId>, bool, bool),
    gold: u16,
    level: u8,
    items: Vec<(Stat, i8)>,
    runes: Option<[goa2::data::Rune; 4]>,
    wish: u8,
    cards: Vec<(CardState, bool, u8)>,
    active: Vec<bool>,
    reveal: Option<Vec<(Stat, i8)>>,
}

fn hero_key(game: &Game, st: &State, h: u8) -> HeroKey {
    let (hs, g) = (&st.heroes[h as usize], &game.heroes[h as usize]);
    let ids: Vec<CardId> = g
        .deck
        .clone()
        .chain(g.ultimate)
        .chain(g.spells.clone())
        .collect();
    HeroKey {
        hand: hs.hand.clone(),
        discard: hs.discard.clone(),
        played: hs.played.clone(),
        current: hs.current,
        extra: (
            hs.extra,
            hs.pending_second,
            st.pending_inputs
                .iter()
                .find(|(x, _)| *x == h)
                .and_then(|p| p.1),
            st.phase == goa2::domain::state::Phase::Planning,
            goa2::engine::phases::planning_open_for_second_card(game, st, h),
        ),
        gold: hs.gold,
        level: hs.level,
        items: hs.items.clone(),
        runes: hs.rune_slots,
        wish: hs.wish_cast_count,
        cards: ids
            .iter()
            .map(|&c| {
                let inst = &st.cards[c as usize];
                (inst.state, inst.facedown, inst.initiative_override)
            })
            .collect(),
        active: ids
            .iter()
            .map(|&c| st.active_effects.iter().any(|e| e.source_card == Some(c)))
            .collect(),
        reveal: st
            .upgrade_reveal
            .as_ref()
            .and_then(|r| r.0.iter().find(|(x, _)| *x == h))
            .map(|(_, items)| items.clone()),
    }
}

/// O herói visto pelo dono e por quem não é.
struct HeroPieces {
    key: HeroKey,
    own: PieceCrc,
    other: PieceCrc,
}

/// O texto que fica no lugar de uma parte enquanto a mensagem é serializada, como o JSON o escreve
/// (o CRC de antes e de depois dele é combinado com o da parte).
const BOARD_MARK: &str = "\u{1}board\u{1}";

fn hero_mark(h: u8, own: bool) -> String {
    format!("\u{1}hero{h}{}\u{1}", u8::from(own))
}

fn mark_json(mark: &str) -> String {
    serde_json::to_string(mark).expect("serializar")
}

/// As partes trocadas por marcas.
struct Marks;

impl Pieces for Marks {
    fn board(&mut self, _: &Game, _: &State) -> Value {
        Value::String(BOARD_MARK.into())
    }

    fn hero(&mut self, _: &Game, _: &State, h: u8, own: bool) -> Value {
        Value::String(hero_mark(h, own))
    }
}

/// O CRC-32 de `text` com cada marca trocada pelo trecho de CRC dela.
fn crc_spliced(text: &str, marks: &[(String, &Crc)]) -> u32 {
    let mut at: Vec<(usize, usize, &Crc)> = marks
        .iter()
        .map(|(m, piece)| {
            (
                text.find(m.as_str()).expect("marca na mensagem"),
                m.len(),
                *piece,
            )
        })
        .collect();
    at.sort_by_key(|a| a.0);
    let mut crc = Crc::new();
    let mut from = 0;
    for (pos, len, piece) in at {
        let mut part = Crc::new();
        part.update(&text.as_bytes()[from..pos]);
        crc.combine(&part);
        crc.combine(piece);
        from = pos + len;
    }
    let mut tail = Crc::new();
    tail.update(&text.as_bytes()[from..]);
    crc.combine(&tail);
    crc.sum()
}

/// O `VIEW_DUMP` escreve só a primeira divergência do processo.
static DUMPED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// A conferência da visão por jogador de uma partida. O tabuleiro e a visão de cada herói são
/// iguais para todos os destinatários e quase nunca mudam de uma decisão para a outra: o teste os
/// serializa uma vez e guarda só o CRC (refeito quando a chave de cada um muda).
#[derive(Default)]
struct ViewCheck {
    board: Option<(BoardKey, PieceCrc)>,
    heroes: Vec<Option<HeroPieces>>,
    /// Mensagens comparadas e, entre elas, as de CRC cru diferente (canônico igual).
    compared: usize,
    raw_differ: usize,
    first_raw: Option<String>,
}

impl ViewCheck {
    /// Põe em dia o tabuleiro e a visão de cada herói para o estado `st`.
    fn refresh(&mut self, game: &Game, st: &State) {
        let key = (st.occupant.to_vec(), st.board_order());
        if self.board.as_ref().is_none_or(|(k, _)| *k != key) {
            self.board = Some((key, piece_crc(&view::board(game, st))));
        }
        self.heroes.resize_with(game.heroes.len(), || None);
        for h in 0..game.heroes.len() as u8 {
            let key = hero_key(game, st, h);
            let slot = &mut self.heroes[h as usize];
            if slot.as_ref().is_none_or(|p| p.key != key) {
                *slot = Some(HeroPieces {
                    own: piece_crc(&view::hero_view(game, st, h, true)),
                    other: piece_crc(&view::hero_view(game, st, h, false)),
                    key,
                });
            }
        }
    }
}

/// Com `VIEW_DUMP=pasta`, escreve a mensagem do Rust de cada destinatário na decisão `n`:
/// `rust-<n>-<destinatário>.json` (chaves ordenadas, para `diff` contra `dump_view.py --out`) e
/// `.raw.json` (na ordem em que o Rust escreve, contra `dump_view.py --raw`). Só a primeira vez
/// do processo: a primeira divergência, ou a decisão de `VIEW_DUMP_AT`. Devolve se escreveu.
fn dump_views(
    game: &Game,
    st: &State,
    n: usize,
    viewers: &[Viewer],
    request: Option<&Value>,
    events: &[Value],
) -> bool {
    let Ok(dir) = std::env::var("VIEW_DUMP") else {
        return false;
    };
    if DUMPED.swap(true, std::sync::atomic::Ordering::Relaxed) {
        return false;
    }
    let dir = std::path::Path::new(&dir);
    let _ = std::fs::create_dir_all(dir);
    for viewer in viewers {
        let msg = message(game, st, *viewer, request, events, &mut view::Full);
        let name = viewer_name(game, *viewer);
        let write = |suffix: &str, v: &Value| {
            let text = serde_json::to_string_pretty(v).expect("serializar") + "\n";
            let _ = std::fs::write(dir.join(format!("rust-{n}-{name}{suffix}.json")), text);
        };
        write("", &sorted(&msg));
        write(".raw", &msg);
    }
    true
}

/// A conferência do contrato (eventos e pedidos) de uma partida.
struct Contract {
    /// Todos os heróis da partida estão prontos: diferença é falha.
    strict: bool,
    /// Comparações que bateram e que não bateram.
    same: usize,
    different: usize,
    /// A primeira diferença, para o relatório.
    first: Option<String>,
    views: ViewCheck,
}

impl Contract {
    /// A visão de cada destinatário na decisão `n` (`d`) contra os CRC gravados (`vh`). Os eventos
    /// da mensagem são os gravados: a conferência dos eventos é a de `events`, e assim o replay
    /// que começa num ponto de retomada também compara a primeira decisão dele.
    fn views(&mut self, game: &Game, st: &State, n: usize, d: &Value) -> Result<(), String> {
        let Some(vh) = d.get("vh") else {
            return Ok(());
        };
        let (Some(want_raw), Some(want_canon)) = (vh[0].as_array(), vh[1].as_array()) else {
            return Err("vh malformado".into());
        };
        let viewers: Vec<Viewer> = (0..game.heroes.len() as u8)
            .map(Viewer::Hero)
            .chain([Viewer::Spectator])
            .collect();
        if want_raw.len() != viewers.len() || want_canon.len() != viewers.len() {
            return Err(format!(
                "vh tem {} destinatários, a partida tem {}",
                want_raw.len(),
                viewers.len()
            ));
        }
        let events: &[Value] = d["events"].as_array().map_or(&[], Vec::as_slice);
        let request = st.request.as_ref().map(|r| request_json(game, st, r));
        if std::env::var("VIEW_DUMP_AT").is_ok_and(|at| at == n.to_string()) {
            dump_views(game, st, n, &viewers, request.as_ref(), events);
        }
        self.views.refresh(game, st);
        let check = &mut self.views;
        let board = &check.board.as_ref().expect("recém-calculado").1;
        let mut bad = None;
        for (i, viewer) in viewers.iter().enumerate() {
            let msg = message(game, st, *viewer, request.as_ref(), events, &mut Marks);
            // As partes que a mensagem leva: o tabuleiro e, de cada herói, a visão do dono ou a
            // de quem não é.
            let mut parts: Vec<(String, &PieceCrc)> = vec![(mark_json(BOARD_MARK), board)];
            for (h, pieces) in check.heroes.iter().enumerate() {
                let pieces = pieces.as_ref().expect("recém-calculado");
                let own = *viewer == Viewer::Hero(h as u8);
                let piece = if own { &pieces.own } else { &pieces.other };
                parts.push((mark_json(&hero_mark(h as u8, own)), piece));
            }
            let raw_parts: Vec<(String, &Crc)> =
                parts.iter().map(|(m, p)| (m.clone(), &p.raw)).collect();
            let canon_parts: Vec<(String, &Crc)> =
                parts.iter().map(|(m, p)| (m.clone(), &p.canon)).collect();
            let raw = crc_spliced(
                &serde_json::to_string(&msg).expect("serializar"),
                &raw_parts,
            );
            let canon = crc_spliced(&canon(&msg), &canon_parts);
            check.compared += 1;
            if u64::from(canon) != want_canon[i].as_u64().unwrap_or(u64::MAX) {
                bad = Some((i, *viewer));
                break;
            }
            if u64::from(raw) != want_raw[i].as_u64().unwrap_or(u64::MAX) {
                check.raw_differ += 1;
                let what = format!(
                    "decisão {n}, {}: mesma visão com as chaves em outra ordem (CRC cru)",
                    viewer_name(game, *viewer)
                );
                if RAW_VIEW_STRICT {
                    return Err(what);
                }
                check.first_raw.get_or_insert(what);
            }
        }
        let Some((i, viewer)) = bad else {
            return Ok(());
        };
        // Diferiu: a mensagem inteira do Rust, para comparar e para escrever.
        let whole = |v: Viewer| message(game, st, v, request.as_ref(), events, &mut view::Full);
        let name = viewer_name(game, viewer);
        let mut why = format!("destinatário {name}: visão diferente (CRC canônico)");
        match d.get("vf").and_then(|f| f.get(i)) {
            Some(want) => {
                let got = whole(viewer);
                why += &format!(
                    "\n  {}",
                    first_diff(&got, want, "").unwrap_or("só a ordem das chaves".into())
                );
            }
            None => {
                why += "\n  sem a visão inteira gravada nesta decisão: tools/conferencia/dump_view.py \
                        --decision N e VIEW_DUMP=pasta mostram as duas";
            }
        }
        if dump_views(game, st, n, &viewers, request.as_ref(), events) {
            why += "\n  mensagens do rust escritas em VIEW_DUMP";
        }
        Err(why)
    }

    fn differs(&mut self, what: String) -> Result<(), String> {
        if self.strict {
            return Err(what);
        }
        self.different += 1;
        self.first.get_or_insert(what);
        Ok(())
    }

    /// Os eventos emitidos desde a comparação anterior contra os gravados. `whole` falso: o
    /// replay começou num ponto de retomada, e os eventos de antes dele ficaram de fora; o que
    /// o Rust emitiu tem de ser o fim da lista gravada.
    fn events(
        &mut self,
        game: &Game,
        st: &mut State,
        want: &Value,
        whole: bool,
    ) -> Result<(), String> {
        let got: Vec<Value> = st
            .take_events()
            .iter()
            .map(|e| event_json(game, st, e))
            .collect();
        // Partida gravada antes de os eventos entrarem no gravador.
        let Some(want) = want.as_array() else {
            return Ok(());
        };
        if got == *want || (!whole && want.ends_with(&got)) {
            self.same += 1;
            return Ok(());
        }
        self.differs(format!(
            "eventos diferentes\n  rust:   {}\n  python: {}",
            json!(got),
            json!(want)
        ))
    }

    /// O pedido como o frontend o recebe contra o `to_dict()` gravado.
    fn request(&mut self, game: &Game, st: &State, want: &Value) -> Result<(), String> {
        if want.is_null() {
            return Ok(());
        }
        let got = request_json(game, st, st.request.as_ref().unwrap());
        if got == *want {
            self.same += 1;
            return Ok(());
        }
        self.differs(format!(
            "pedido (JSON) diferente\n  rust:   {got}\n  python: {want}"
        ))
    }

    fn summary(&self) -> String {
        let mut line = match &self.first {
            None => format!("contrato igual em {} comparações", self.same),
            Some(first) => format!(
                "contrato: {} iguais, {} diferentes; a primeira: {}",
                self.same,
                self.different,
                first
                    .replace('\n', " ")
                    .chars()
                    .take(400)
                    .collect::<String>()
            ),
        };
        if self.views.compared > 0 {
            line += &format!("; visões: {} mensagens", self.views.compared);
            if let Some(first) = &self.views.first_raw {
                line += &format!(
                    ", {} com o CRC cru diferente (a primeira: {first})",
                    self.views.raw_differ
                );
            }
        }
        line
    }
}

/// O nome do destinatário nas mensagens e nos arquivos de `VIEW_DUMP`.
fn viewer_name(game: &Game, viewer: Viewer) -> String {
    match viewer {
        Viewer::Hero(h) => game.heroes[h as usize].id.clone(),
        Viewer::Spectator => "spectator".into(),
        Viewer::All => "all".into(),
    }
}

/// Refaz decisões gravadas; devolve quantas concordaram e onde parou. `first` é o número
/// da primeira delas na partida (para as mensagens). `whole`: o replay vem desde o começo da
/// partida (os eventos da primeira decisão estão inteiros).
fn replay(
    game: &Game,
    st: &mut State,
    decisions: &[Value],
    first: usize,
    contract: &mut Contract,
    mut whole: bool,
) -> Result<(usize, String), String> {
    // A visão: todas as decisões do replay desde o começo; nos trechos, só a primeira, que é a
    // que sai direto da foto carregada (as outras andam pelo motor, já conferido no replay).
    let every_view = whole;
    for (i, d) in decisions.iter().enumerate() {
        // A decisão concordou (resumo e ofertas) e foi respondida; um "não portado" depois
        // disso ainda a conta.
        let mut agreed = false;
        let step = catch_unwind(AssertUnwindSafe(|| -> Result<(), String> {
            advance(game, st)?;
            let got = digest(game, st);
            if got != d["state"] {
                return Err(format!(
                    "resumo diferente\n  rust:   {got}\n  python: {}",
                    d["state"]
                ));
            }
            contract.events(game, st, &d["events"], whole)?;
            whole = true;
            if every_view || i == 0 {
                contract.views(game, st, first + i, d)?;
            }
            if d["kind"] == "planning" {
                if st.phase != Phase::Planning {
                    return Err(format!("python planeja, rust está em {:?}", st.phase));
                }
                let hid = d["hero"].as_str().unwrap();
                let h = game.heroes.iter().position(|g| g.id == hid).unwrap() as u8;
                let mut hand: Vec<String> = st.heroes[h as usize]
                    .hand
                    .iter()
                    .map(|c| game.cards[*c as usize].id.clone())
                    .collect();
                hand.sort();
                if json!(hand) != d["options"] {
                    return Err(format!("mão diferente: {hand:?} × {}", d["options"]));
                }
                agreed = true;
                let before = st.phase;
                match d["answer"].as_str() {
                    None => {
                        goa2::engine::phases::pass_turn(game, st, h).map_err(|e| e.to_string())?
                    }
                    // O "terminei" de quem joga duas cartas (Emmitt com a ultimate).
                    Some("FINISH") => goa2::engine::phases::finish_planning(game, st, h)
                        .map_err(|e| e.to_string())?,
                    Some(cid) => {
                        let c = st.heroes[h as usize]
                            .hand
                            .iter()
                            .copied()
                            .find(|c| game.cards[*c as usize].id == cid)
                            .unwrap();
                        goa2::engine::phases::commit_card(game, st, h, c)
                            .map_err(|e| e.to_string())?;
                    }
                }
                if st.phase != before {
                    process_stack(game, st);
                }
                return Ok(());
            }
            let Some(req) = st.request.clone() else {
                return Err(format!("python pede {} e o rust não tem pedido", d["type"]));
            };
            let player = match req.player {
                Player::Hero(h) => game.heroes[h as usize].id.clone(),
                Player::Team(t) => format!("team:{}", t.name()),
                Player::Simultaneous => "simultaneous".into(),
            };
            if req.kind == ReqKind::UpgradePhase {
                // O gravador escreve [[herói, pares ordenados]]; o Rust oferece as cartas dos
                // pares em sequência, par a par.
                let mut by_hero: std::collections::BTreeMap<String, Vec<Vec<String>>> =
                    Default::default();
                for pair in req.options.chunks(2) {
                    let ids = |s: &Sel| match s {
                        Sel::Card(c) => (*c, game.cards[*c as usize].id.clone()),
                        _ => panic!("opção de upgrade sem carta"),
                    };
                    let (c0, id0) = ids(&pair[0]);
                    let mut ids = vec![id0, ids(&pair[1]).1];
                    ids.sort();
                    let h = game.card_owner(c0).unwrap();
                    by_hero
                        .entry(game.heroes[h as usize].id.clone())
                        .or_default()
                        .push(ids);
                }
                let got: Value = by_hero
                    .into_iter()
                    .map(|(h, mut pairs)| {
                        pairs.sort();
                        json!([h, pairs])
                    })
                    .collect();
                if (req.kind.name(), player.as_str(), &got)
                    != (
                        d["type"].as_str().unwrap(),
                        d["player"].as_str().unwrap(),
                        &d["options"],
                    )
                {
                    return Err(format!(
                        "pedido de upgrade diferente\n  rust:   {player} {got}\n  python: {} {}",
                        d["player"], d["options"]
                    ));
                }
                contract.request(game, st, &d["request"])?;
                let cid = d["answer"]["card_id"]
                    .as_str()
                    .ok_or("upgrade sem resposta")?;
                let sel = *req
                    .options
                    .iter()
                    .find(|o| matches!(o, Sel::Card(c) if game.cards[*c as usize].id == cid))
                    .unwrap();
                agreed = true;
                submit_input(st, sel).map_err(|e| e.to_string())?;
                process_stack(game, st);
                return Ok(());
            }
            // As regras: o conjunto das opções (em ordem canônica, como o gravador as escreve).
            let mut options: Vec<(String, Sel)> = req
                .options
                .iter()
                .map(|o| (canon(&selection_json(game, st, o)), *o))
                .collect();
            options.sort_by(|a, b| a.0.cmp(&b.0));
            let want: Vec<String> = d["options"].as_array().unwrap().iter().map(canon).collect();
            let got_req = (
                req.kind.name(),
                player.as_str(),
                req.can_skip,
                options.iter().map(|o| o.0.clone()).collect::<Vec<_>>(),
            );
            let want_req = (
                d["type"].as_str().unwrap(),
                d["player"].as_str().unwrap(),
                d["can_skip"].as_bool().unwrap(),
                want,
            );
            if got_req != want_req {
                return Err(format!(
                    "pedido diferente\n  rust:   {got_req:?}\n  python: {want_req:?}"
                ));
            }
            // O contrato: o pedido inteiro, com o texto e as opções na ordem do Python.
            contract.request(game, st, &d["request"])?;
            // Uma resposta torta (`gravar_situacoes.py`): uma casa, carta, unidade ou número que o
            // pedido não ofereceu. O passo a recusa e repete o pedido, como o Python.
            if d["crooked"] == true {
                // Uma casa ({q, r, s}), um número, uma carta ou uma unidade (o id).
                let c = |k: &str| d["answer"][k].as_i64().map(|v| v as i8);
                let sel = match (d["answer"].as_str(), d["answer"].as_i64(), c("q"), c("r")) {
                    (_, Some(n), _, _) => Some(Sel::Int(n)),
                    (Some(id), _, _, _) => game
                        .cards
                        .iter()
                        .position(|card| card.id == id)
                        .map(|i| Sel::Card(i as CardId))
                        .or_else(|| {
                            st.entities
                                .iter()
                                .position(|e| game.entity_py_id(e) == id)
                                .map(|e| Sel::Entity(e as EntityId))
                        })
                        // Um texto que não é número (`int("abc")` falha no Python): o motor do Rust
                        // não tem como guardá-lo (o servidor o recusa antes, diferença de propósito
                        // da seção 7 do desenho do servidor); chega ao passo qualquer escolha que
                        // não é número, e o desfecho é o mesmo: o pedido se repete.
                        .or_else(|| {
                            (req.kind == ReqKind::SelectNumber).then_some(Sel::Choice(Choice::Skip))
                        }),
                    (None, None, Some(q), Some(r)) => Some(Sel::Hex(Hex::new(q, r))),
                    _ => None,
                };
                let sel =
                    sel.ok_or_else(|| format!("resposta torta sem valor: {}", d["answer"]))?;
                agreed = true;
                submit_input(st, sel).map_err(|e| e.to_string())?;
                process_stack(game, st);
                return Ok(());
            }
            let answer = canon(&d["answer"]);
            let sel = match options.iter().find(|o| o.0 == answer) {
                Some(o) => o.1,
                None if d["answer"] == "SKIP" && req.can_skip => Sel::Choice(Choice::Skip),
                None if d["answer"] == "DONE" && req.can_skip => Sel::Choice(Choice::Done),
                None => return Err(format!("resposta {answer} fora das opções")),
            };
            agreed = true;
            submit_input(st, sel).map_err(|e| e.to_string())?;
            process_stack(game, st);
            Ok(())
        }));
        match step {
            Ok(Ok(())) => {}
            Ok(Err(e)) => return Err(format!("decisão {}: {e}", first + i)),
            Err(panic) => {
                let msg = panic_message(panic);
                if msg.starts_with("não portado") {
                    return Ok((i + agreed as usize, msg));
                }
                return Err(format!("decisão {}: pânico: {msg}", first + i));
            }
        }
    }
    Ok((decisions.len(), "fim da partida".into()))
}

/// Compara dois estados por inteiro (o `Debug`), apontando a primeira linha diferente.
fn same_state(got: &State, want: &State) -> Result<(), String> {
    let (a, b) = (format!("{got:#?}"), format!("{want:#?}"));
    if a == b {
        return Ok(());
    }
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let i = a
        .iter()
        .zip(&b)
        .position(|(x, y)| x != y)
        .unwrap_or(a.len().min(b.len()));
    let context = |v: &[&str]| v[i.saturating_sub(8)..(i + 3).min(v.len())].join("\n");
    Err(format!(
        "estado diferente na linha {i}\n--- rust:\n{}\n--- foto:\n{}",
        context(&a),
        context(&b)
    ))
}

fn point_name(p: &Value) -> String {
    match p["point"].as_str().unwrap() {
        "end_phase" => format!("rodada {} (fim do turno 4)", p["round"]),
        _ => format!("rodada {} turno {}", p["round"], p["turn"]),
    }
}

/// Roda até o fim da partida (ou até o ponto seguinte), tratando o "não portado".
fn finish(game: &Game, st: &mut State) -> Result<Option<String>, String> {
    match catch_unwind(AssertUnwindSafe(|| {
        if st.phase == Phase::GameOver {
            Ok(())
        } else {
            advance(game, st)
        }
    })) {
        Ok(r) => r.map(|()| None),
        Err(panic) => {
            let msg = panic_message(panic);
            if msg.starts_with("não portado") {
                Ok(Some(msg))
            } else {
                Err(format!("pânico: {msg}"))
            }
        }
    }
}

/// Refaz um trecho: do ponto `p` até o próximo ponto (ou até o fim da partida). Ao chegar a
/// um começo de turno, onde o Rust para sozinho, confere o estado inteiro contra a foto; ao
/// chegar ao fim da partida, o vencedor, o resumo final e os eventos do fim.
fn segment(
    game: &Game,
    p: &Value,
    next: Option<&Value>,
    decisions: &[Value],
    end_of_game: &Value,
    contract: &mut Contract,
) -> Result<String, String> {
    let mut st = match goa2::engine::snapshot::load(game, p) {
        Ok(st) => st,
        Err(why) => return Ok(format!("pulado: {why}")),
    };
    if digest(game, &st) != p["digest"] {
        return Err(format!(
            "foto carregada com resumo diferente\n  rust:   {}\n  python: {}",
            digest(game, &st),
            p["digest"]
        ));
    }
    st.events = Events::on();
    let start = p["decision"].as_u64().unwrap() as usize;
    let end = next.map_or(decisions.len(), |n| {
        n["decision"].as_u64().unwrap() as usize
    });
    if p["point"] == "end_phase"
        && let Err(panic) = catch_unwind(AssertUnwindSafe(|| {
            goa2::engine::phases::start_end_phase(game, &mut st)
        }))
    {
        let msg = panic_message(panic);
        if msg.starts_with("não portado") {
            return Ok(format!("0 de {} decisões; {msg}", end - start));
        }
        return Err(format!("start_end_phase: pânico: {msg}"));
    }
    let (n, stop) = replay(
        game,
        &mut st,
        &decisions[start..end],
        start,
        contract,
        false,
    )?;
    // Um "não portado" ao processar a resposta da última decisão do trecho também encerra o
    // trecho: o passo que entrou em pânico já saiu da pilha e o estado não vale mais.
    if n < end - start || stop.starts_with("não portado") {
        return Ok(format!("{n} de {} decisões; {stop}", end - start));
    }
    // O ponto arrumado pelo gravador de situações (`gravar_situacoes.py`) vem de uma arrumação do
    // Python sem decisão: o trecho que chega a ele não tem estado para comparar.
    if next.is_some_and(|x| x["point"] == "end_phase" || x["arranged"] == true) {
        return Ok(format!("{n} de {n} decisões; chegou ao ponto seguinte"));
    }
    if let Some(msg) =
        finish(game, &mut st).map_err(|e| format!("a caminho do ponto seguinte: {e}"))?
    {
        return Ok(format!(
            "{n} de {n} decisões; {msg} (antes do ponto seguinte)"
        ));
    }
    let Some(next) = next else {
        let winner = match st.individual_winner {
            Some(h) => Some(game.heroes[h as usize].id.as_str()),
            None => st.winner.map(|t| t.name()),
        };
        // A partida cortada por `--max-rounds` (os cenários) ou pelo teto de passos do Python (uma
        // caça que não acaba) para sem vencedor: só o resumo final conta.
        let capped = matches!(
            end_of_game["reason"].as_str(),
            Some("max_rounds" | "max_steps")
        );
        if (!capped && (st.phase != Phase::GameOver || json!(winner) != end_of_game["winner"]))
            || digest(game, &st) != end_of_game["final"]
        {
            return Err(format!(
                "fim da partida diferente\n  rust:   {:?} {winner:?} {}\n  python: {} {}",
                st.phase,
                digest(game, &st),
                end_of_game["winner"],
                end_of_game["final"]
            ));
        }
        contract
            .events(game, &mut st, &end_of_game["events"], n > 0)
            .map_err(|e| format!("no fim da partida: {e}"))?;
        if capped {
            return Ok(format!("{n} de {n} decisões; corte da partida igual"));
        }
        return Ok(format!(
            "{n} de {n} decisões; fim da partida igual (vencedor {})",
            end_of_game["winner"]
        ));
    };
    // Os eventos ficam fora da comparação: a foto não os tem.
    st.events = Events::default();
    match goa2::engine::snapshot::load(game, next) {
        Ok(want) => same_state(&st, &want).map_err(|e| format!("no ponto seguinte: {e}"))?,
        Err(_) if digest(game, &st) != next["digest"] => {
            return Err("no ponto seguinte: resumo diferente".into());
        }
        Err(_) => {}
    }
    Ok(format!(
        "{n} de {n} decisões; chegou ao ponto seguinte, estado igual"
    ))
}

#[test]
fn games_follow_the_reference() {
    quiet_not_ported();
    let heroes = goa2::data::heroes().unwrap();
    // Cada partida em andamento ocupa ~130 MB: 8 ao mesmo tempo chegam a ~930 MB. `TRACE_JOBS=n`
    // limita (1 é uma por vez, ~140 MB).
    let workers = std::env::var("TRACE_JOBS")
        .ok()
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get().min(8)));
    let queue = Mutex::new(traces().enumerate());
    let done = Mutex::new(Vec::new());
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| {
                loop {
                    // A leitura da partida fica sob a trava; a conferência, fora dela.
                    let next = queue.lock().unwrap().next();
                    let Some((i, (file, g))) = next else { break };
                    let outcome = check_game(&heroes, &file, &g);
                    done.lock().unwrap().push((i, outcome));
                }
            });
        }
    });
    let mut done = done.into_inner().unwrap();
    done.sort_by_key(|(i, _)| *i);
    let games = done.len();
    let mut report = Vec::new();
    let mut failures = Vec::new();
    let mut compared = 0;
    for (_, o) in done {
        report.extend(o.report);
        failures.extend(o.failures);
        compared += o.compared;
    }
    report.push(format!(
        "{games} partidas; contrato (eventos e pedidos) igual em {compared} comparações do replay desde o começo"
    ));
    println!("{}", report.join("\n"));
    assert!(games > 0);
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

/// O que a conferência de uma partida deixa para o relatório.
#[derive(Default)]
struct Outcome {
    report: Vec<String>,
    failures: Vec<String>,
    /// Comparações de contrato que bateram no replay desde o começo.
    compared: usize,
}

/// Refaz uma partida gravada: o replay desde o começo e depois trecho a trecho.
fn check_game(heroes: &[HeroDef], file: &str, g: &Value) -> Outcome {
    let ready = |name: &Value| {
        let def = heroes.iter().find(|h| h.name == name.as_str().unwrap());
        def.is_some_and(|h| goa2::effects::hero_is_ready(h).unwrap())
    };
    let mut report = Vec::new();
    let mut failures = Vec::new();
    let mut compared = 0;
    // `loop` de uma volta: cada saída antecipada da partida é um `break`.
    'game: {
        let head = &g["game"];
        // A mesa e o jogador entram no nome da partida: numa caça em escala a semente se repete.
        let names = |side: &str| {
            let list: Vec<&str> = head[side]
                .as_array()
                .map(|a| a.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            list.join("+")
        };
        let seed = format!(
            "{} ({} x {}, {} {})",
            head["seed"],
            names("red"),
            names("blue"),
            head["game_type"].as_str().unwrap_or("?"),
            head["agent"].as_str().unwrap_or("random"),
        );
        let (game, mut st) = new_game(heroes, head);
        // A criação: o resumo, e a foto do começo carrega no mesmo estado que `create_game`.
        if digest(&game, &st) != head["initial"] {
            failures.push(format!(
                "{file} semente {seed}: criação com resumo diferente"
            ));
            break 'game;
        }
        let loaded = goa2::engine::snapshot::load(&game, &g["points"][0]).unwrap();
        if let Err(e) = same_state(&loaded, &st) {
            failures.push(format!("{file} semente {seed}: foto inicial: {e}"));
            break 'game;
        }
        let decisions = g["decisions"].as_array().unwrap();
        if decisions.is_empty() {
            break 'game;
        }
        let players = head["red"].as_array().unwrap().iter();
        let mut contract = Contract {
            strict: players.chain(head["blue"].as_array().unwrap()).all(ready),
            same: 0,
            different: 0,
            first: None,
            views: ViewCheck::default(),
        };
        st.events = Events::on();
        // Cenário (`gravar_empurrao.py`): o Python arrumou o estado no meio da partida, sem
        // decisão, então o replay desde o começo não vale; só os trechos a partir das fotos.
        if head["scenario"].is_null() {
            match replay(&game, &mut st, decisions, 0, &mut contract, true) {
                Ok((n, stop)) => {
                    // Herói pronto não chega a um `not_ported!`: parar antes do fim é falha.
                    if contract.strict && stop != "fim da partida" {
                        failures.push(format!(
                            "{file} semente {seed}: partida de heróis prontos parou em {n} de {} decisões: {stop}",
                            decisions.len()
                        ));
                    }
                    let mut line = format!(
                        "{file} semente {seed}: {n} de {} decisões; {stop}",
                        decisions.len()
                    );
                    // A partida inteira: os eventos de depois da última decisão.
                    if stop == "fim da partida" {
                        let end = finish(&game, &mut st).and_then(|stopped| match stopped {
                            Some(msg) => Ok(format!("; {msg}")),
                            None => contract
                                .events(&game, &mut st, &g["end"]["events"], true)
                                .map(|()| String::new()),
                        });
                        match end {
                            Ok(more) => line += &more,
                            Err(e) => failures.push(format!("{file} semente {seed}: no fim: {e}")),
                        }
                    }
                    report.push(format!("{line}; {}", contract.summary()));
                }
                Err(e) => failures.push(format!("{file} semente {seed}: {e}")),
            }
        }
        compared += contract.same;
        // Trecho a trecho, a partir de cada ponto de retomada.
        let points = g["points"].as_array().unwrap();
        let (mut reached, mut skipped) = (0, 0);
        for (i, p) in points.iter().enumerate() {
            let name = format!("{file} semente {seed} trecho {i}, {}", point_name(p));
            match segment(
                &game,
                p,
                points.get(i + 1),
                decisions,
                &g["end"],
                &mut contract,
            ) {
                Ok(line) => {
                    if contract.strict && line.contains("não portado") {
                        failures.push(format!(
                            "{name}: heróis prontos chegaram a um não portado: {line}"
                        ));
                    }
                    reached += (line.contains("chegou ao ponto seguinte")
                        || line.contains("fim da partida igual"))
                        as usize;
                    skipped += line.starts_with("pulado") as usize;
                    report.push(format!("  {name}: {line}"));
                }
                Err(e) => failures.push(format!("{name}: {e}")),
            }
        }
        report.push(format!(
            "{file} semente {seed}: {} trechos, {reached} chegaram ao ponto seguinte (ou ao fim igual), {skipped} pulados; {} mensagens de visão comparadas no replay e nos trechos",
            points.len(),
            contract.views.compared
        ));
    }
    Outcome {
        report,
        failures,
        compared,
    }
}
