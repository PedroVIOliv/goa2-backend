//! Replays compartilhados: o link que fecha a partida (`goa2/server/shares.py`, `share_bake.py`,
//! `share_mint.py`).
//!
//! Um compartilhamento é um token que dá acesso de leitura ao replay de **uma** partida acabada, sem
//! ser administrador. O token é a credencial, e não leva o id da partida. A partida é **assada**
//! uma vez: refeita do log do começo ao fim com a visão onisciente, e cada posição vira um corpo
//! `{view, position, winner}`. Depois disso servir uma posição é ler um arquivo, sem motor.
//!
//! O formato no disco é o do Python, e os dois servidores leem os compartilhamentos um do outro
//! (os links já distribuídos continuam valendo):
//!
//! ```text
//! shares/.by-game/<sha256(game_id)>.json   {"game_id","token"}: partida -> link
//! shares/<token>/meta.json                 setup, decisões, total, grupos
//! shares/<token>/g0000.json.br             posições 0..K, em brotli
//! shares/<token>/g0175.json.br             posições 175.., em brotli
//! ```
//!
//! Um grupo é uma foto inteira (o `keyframe`) mais um patch RFC 6902 por posição seguinte:
//! `{"start": 175, "keyframe": {...}, "patches": [[op, ...], ...]}`. Posições vizinhas diferem em
//! uma decisão, então o patch tem ~1,7 KB contra ~120 KB da foto. O grupo fecha quando os patches
//! comprimidos pesam o dobro da foto comprimida (ou em 512 patches).
//!
//! **Memória.** O bake guarda duas posições (a anterior e a atual, `Value`) e o grupo aberto como
//! texto; nada cresce com o tamanho da partida além do texto do grupo (no máximo 512 patches).

use crate::ids;
use crate::replays::{self, Loaded, raw};
use flate2::write::GzEncoder;
use flate2::{Compress, Compression, FlushCompress};
use goa2::data::HeroDef;
use goa2::domain::board::Board;
use goa2::engine::replay;
use goa2::engine::session::GameOptions;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// O formato dos arquivos: 2 são grupos; sem a marca (1) é um arquivo gzip por posição, que os
/// compartilhamentos mais antigos do Python ainda têm e que só se lê.
pub const SHARE_FORMAT: u32 = 2;

/// Qualidade 9: a 11 cada grupo custa 1,7 s contra 47 ms no Raspberry, por 15% de ganho.
const BROTLI_QUALITY: i32 = 9;
/// Janela de 1 MiB (o Python usa 4 MiB, o padrão): um grupo tem algumas centenas de KB, então o
/// tamanho sai igual (medido em 1.648 decisões: 356.323 contra 356.324 bytes) e o pico do bake cai
/// 6 MB (42 para 36 MB).
const BROTLI_WINDOW: i32 = 20;
const GZIP_FALLBACK_LEVEL: u32 = 6;
/// O grupo fecha quando os patches comprimidos passam de duas vezes a foto comprimida.
const BUDGET_MULTIPLE: u64 = 2;
/// Medir o tamanho a cada 8 patches, e não a cada um.
const CHECK_EVERY: usize = 8;
/// Teto de um grupo, haja o orçamento que houver.
const MAX_GROUP: usize = 512;

const GAME_INDEX_DIR: &str = ".by-game";
const GAME_INDEX_READY: &str = ".complete";

/// Os caracteres de um token (`secrets.token_urlsafe`): qualquer outra coisa é um link que não
/// existe, e nunca vira caminho de arquivo.
pub fn token_ok(token: &str) -> bool {
    !token.is_empty()
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn share_dir(root: &Path, token: &str) -> Option<PathBuf> {
    token_ok(token).then(|| root.join(token))
}

fn group_name(start: usize) -> String {
    format!("g{start:04}.json.br")
}

/// `{start, count}` de um grupo no `meta.json`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
pub struct GroupRef {
    pub start: usize,
    pub count: usize,
}

fn one() -> u32 {
    1
}

/// O `meta.json`, como o Python o grava (as chaves nesta ordem).
#[derive(Serialize, Deserialize)]
pub struct Meta {
    pub token: String,
    pub game_id: String,
    pub setup: Box<RawValue>,
    pub decisions: Box<RawValue>,
    #[serde(default)]
    pub total_decisions: usize,
    #[serde(default)]
    pub engine: Option<Box<RawValue>>,
    #[serde(default)]
    pub created_at: Option<f64>,
    #[serde(default = "one")]
    pub format: u32,
    #[serde(default)]
    pub groups: Vec<GroupRef>,
    #[serde(default)]
    pub size_bytes: u64,
}

impl Meta {
    pub fn is_grouped(&self) -> bool {
        self.format >= 2
    }

    /// `group_start_for`: o grupo que tem a posição é o último que começa nela ou antes. Sem lista
    /// de grupos (meta danificado), o primeiro.
    pub fn group_start_for(&self, index: usize) -> usize {
        self.groups
            .iter()
            .take_while(|g| g.start <= index)
            .last()
            .map_or(0, |g| g.start)
    }
}

/// O `meta.json` do token, ou `None` se o token não existe, foi revogado ou o arquivo não se lê:
/// desconhecido, malformado e revogado são o mesmo 404.
pub fn load_meta(root: &Path, token: &str) -> Option<Meta> {
    let path = share_dir(root, token)?.join("meta.json");
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// O que `GET /shares` mostra de cada link (o `meta.json` sem o setup nem as decisões).
#[derive(Deserialize)]
struct Summary {
    token: String,
    game_id: String,
    #[serde(default)]
    total_decisions: usize,
    #[serde(default)]
    created_at: Option<f64>,
    #[serde(default)]
    engine: Option<Box<RawValue>>,
    #[serde(default)]
    size_bytes: u64,
}

/// `GET /shares`: os links vivos, do mais novo para o mais velho; diretório que não se lê sai da
/// lista.
pub fn list(root: &Path) -> Vec<Value> {
    let mut found = Vec::new();
    for summary in summaries(root) {
        found.push((summary.created_at.unwrap_or(0.0), summary));
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    found
        .into_iter()
        .map(|(_, s)| {
            // `engine` e `created_at` ausentes saem `null`, como o `m.get(...)` do Python.
            let mut entry = serde_json::Map::new();
            entry.insert("token".into(), json!(s.token));
            entry.insert("game_id".into(), json!(s.game_id));
            entry.insert("total_decisions".into(), json!(s.total_decisions));
            entry.insert("created_at".into(), json!(s.created_at));
            entry.insert(
                "engine".into(),
                s.engine
                    .and_then(|e| serde_json::from_str(e.get()).ok())
                    .unwrap_or(Value::Null),
            );
            entry.insert("size_bytes".into(), json!(s.size_bytes));
            Value::Object(entry)
        })
        .collect()
}

fn summaries(root: &Path) -> Vec<Summary> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| fs::read(e.path().join("meta.json")).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .collect()
}

/// `revoke_share`: apaga o diretório do link (e o índice, se ainda aponta para ele).
pub fn revoke(root: &Path, token: &str) -> bool {
    let meta = load_meta(root, token);
    let Some(dir) = share_dir(root, token).filter(|d| d.is_dir()) else {
        return false;
    };
    if fs::remove_dir_all(&dir).is_err() {
        return false;
    }
    if let Some(meta) = meta {
        remove_game_index(root, &meta.game_id, token);
    }
    true
}

// ---- Índice partida -> link ----------------------------------------------------------------------

fn game_index_path(root: &Path, game_id: &str) -> PathBuf {
    let digest = Sha256::digest(game_id.as_bytes());
    let hex: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    root.join(GAME_INDEX_DIR).join(format!("{hex}.json"))
}

/// Grava um arquivo pequeno de uma vez (nunca um pela metade).
fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let name = path
        .file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
    let staged = path.with_file_name(format!(".{name}.{}.tmp", ids::hex(ids::random_u128()?)));
    let result = fs::write(&staged, text).and_then(|()| fs::rename(&staged, path));
    if result.is_err() {
        let _ = fs::remove_file(&staged);
    }
    result
}

fn write_game_index(root: &Path, game_id: &str, token: &str) -> io::Result<()> {
    let text = serde_json::to_string(&json!({"game_id": game_id, "token": token}))
        .map_err(io::Error::other)?;
    write_atomic(&game_index_path(root, game_id), &text)
}

/// Tira o índice só se ainda nomeia este link (um link mais novo pode ter tomado o lugar).
fn remove_game_index(root: &Path, game_id: &str, token: &str) {
    let path = game_index_path(root, game_id);
    let Ok(text) = fs::read_to_string(&path) else {
        return;
    };
    let record: Option<Value> = serde_json::from_str(&text).ok();
    let ours = record.as_ref().is_none_or(|r| {
        r.get("game_id").and_then(Value::as_str) == Some(game_id)
            && r.get("token").and_then(Value::as_str) == Some(token)
    });
    if ours {
        let _ = fs::remove_file(path);
    }
}

/// O índice diz um link, e o link existe e é desta partida.
fn indexed(root: &Path, game_id: &str) -> Option<String> {
    let path = game_index_path(root, game_id);
    let record: Value = serde_json::from_str(&fs::read_to_string(&path).ok()?).ok()?;
    let token = record
        .get("token")
        .and_then(Value::as_str)
        .filter(|_| record.get("game_id").and_then(Value::as_str) == Some(game_id))?;
    match load_meta(root, token) {
        Some(m) if m.game_id == game_id && m.token == token => Some(token.to_string()),
        _ => {
            // Índice velho ou danificado: sai, e quem chama procura de novo.
            let _ = fs::remove_file(path);
            None
        }
    }
}

/// Indexa os links que ainda não têm índice (os de antes do índice, ou assados por um servidor que
/// não o gravou) e deixa a marca de que acabou. Um diretório que não se lê deixa a marca de fora: a
/// próxima chamada tenta de novo.
fn index_existing(root: &Path) {
    let ready = root.join(GAME_INDEX_DIR).join(GAME_INDEX_READY);
    if ready.is_file() {
        return;
    }
    let mut seen = std::collections::HashSet::new();
    // Os mais novos primeiro: se um jogo tem dois links, vale o mais novo.
    let mut all = summaries(root);
    all.sort_by(|a, b| {
        b.created_at
            .unwrap_or(0.0)
            .total_cmp(&a.created_at.unwrap_or(0.0))
    });
    let readable = all.len();
    for summary in all {
        if seen.insert(summary.game_id.clone()) {
            let _ = write_game_index(root, &summary.game_id, &summary.token);
        }
    }
    let present = fs::read_dir(root).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
            .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
            .count()
    });
    if readable >= present {
        let _ = write_atomic(&ready, "1");
    }
}

/// `share_for_game`: o link vivo da partida, se há. Com o índice é uma leitura; a primeira falta
/// de índice faz uma varredura única e deixa a marca.
pub fn share_for_game(root: &Path, game_id: &str) -> Option<String> {
    if let Some(token) = indexed(root, game_id) {
        return Some(token);
    }
    let had_index = game_index_path(root, game_id).exists();
    if !root.join(GAME_INDEX_DIR).join(GAME_INDEX_READY).is_file() {
        index_existing(root);
        return indexed(root, game_id);
    }
    // Um índice que existia e apontava para um link que sumiu pode ser uma exclusão interrompida:
    // varre. Uma falta comum depois da migração volta sem varrer.
    if !had_index {
        return None;
    }
    let found = summaries(root).into_iter().find(|s| s.game_id == game_id)?;
    let _ = write_game_index(root, game_id, &found.token);
    Some(found.token)
}

// ---- Assar ---------------------------------------------------------------------------------------

/// Por que um log não virou compartilhamento.
#[derive(Debug, PartialEq)]
pub enum BakeError {
    /// A partida não tem vencedor.
    Unfinished,
    /// O log não se refaz: `at` decisões aplicadas e o motivo.
    Drift { at: usize, error: String },
    /// O disco.
    Io(String),
}

impl From<io::Error> for BakeError {
    fn from(e: io::Error) -> BakeError {
        BakeError::Io(e.to_string())
    }
}

/// Os patches de uma passada, já em texto: `[{"op":...},...]`.
struct Ops {
    buf: Vec<u8>,
    any: bool,
}

impl Ops {
    fn new() -> Ops {
        Ops {
            buf: vec![b'['],
            any: false,
        }
    }

    fn op(&mut self, op: &str, path: &str, value: Option<&Value>) {
        if self.any {
            self.buf.push(b',');
        }
        self.any = true;
        self.buf.extend_from_slice(br#"{"op":""#);
        self.buf.extend_from_slice(op.as_bytes());
        self.buf.extend_from_slice(br#"","path":"#);
        // `to_writer` num `Vec` não falha; o texto do caminho sai escapado como JSON.
        let _ = serde_json::to_writer(&mut self.buf, path);
        if let Some(value) = value {
            self.buf.extend_from_slice(br#","value":"#);
            let _ = serde_json::to_writer(&mut self.buf, value);
        }
        self.buf.push(b'}');
    }

    fn finish(mut self) -> Vec<u8> {
        self.buf.push(b']');
        self.buf
    }
}

/// O `~` e a `/` de uma chave num ponteiro JSON (RFC 6901).
fn push_key(path: &mut String, key: &str) {
    path.push('/');
    for c in key.chars() {
        match c {
            '~' => path.push_str("~0"),
            '/' => path.push_str("~1"),
            c => path.push(c),
        }
    }
}

/// O patch RFC 6902 que leva `left` a `right`: objetos chave a chave, listas posição a posição
/// (`remove` no fim, `add` no fim), o resto por `replace`. Só `add`, `remove` e `replace`.
fn diff(left: &Value, right: &Value, path: &mut String, ops: &mut Ops) {
    match (left, right) {
        (Value::Object(a), Value::Object(b)) => {
            for (key, new) in b {
                let at = path.len();
                push_key(path, key);
                match a.get(key) {
                    Some(old) => diff(old, new, path, ops),
                    None => ops.op("add", path, Some(new)),
                }
                path.truncate(at);
            }
            for key in a.keys().filter(|k| !b.contains_key(*k)) {
                let at = path.len();
                push_key(path, key);
                ops.op("remove", path, None);
                path.truncate(at);
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            // Cada remoção encurta a lista: o índice da seguinte é o mesmo.
            let mut shift = 0;
            for i in 0..a.len().max(b.len()) {
                let at = path.len();
                path.push('/');
                path.push_str(&(i - shift).to_string());
                match (a.get(i), b.get(i)) {
                    (Some(old), Some(new)) => diff(old, new, path, ops),
                    (Some(_), None) => {
                        shift += 1;
                        ops.op("remove", path, None);
                    }
                    (None, Some(new)) => ops.op("add", path, Some(new)),
                    (None, None) => {}
                }
                path.truncate(at);
            }
        }
        _ if left == right => {}
        _ => ops.op("replace", path, Some(right)),
    }
}

pub fn make_patch(left: &Value, right: &Value) -> Vec<u8> {
    let mut ops = Ops::new();
    diff(left, right, &mut String::new(), &mut ops);
    ops.finish()
}

/// Mede, sem guardar nada, quanto um texto comprime a nível 1 (um fluxo só, com descarga a cada
/// medida): é o que o Python faz com `gzip.compress(.., 1)` para decidir onde fechar o grupo.
struct Proxy {
    stream: Compress,
}

impl Proxy {
    fn new() -> Proxy {
        Proxy {
            stream: Compress::new(Compression::fast(), false),
        }
    }

    /// Acrescenta `data` ao fluxo e devolve os bytes comprimidos até aqui.
    fn feed(&mut self, mut data: &[u8]) -> u64 {
        let mut out = [0u8; 16 * 1024];
        loop {
            let (in_before, out_before) = (self.stream.total_in(), self.stream.total_out());
            if self
                .stream
                .compress(data, &mut out, FlushCompress::Sync)
                .is_err()
            {
                break;
            }
            let used = (self.stream.total_in() - in_before) as usize;
            data = &data[used..];
            let produced = (self.stream.total_out() - out_before) as usize;
            if data.is_empty() && produced < out.len() {
                break;
            }
        }
        self.stream.total_out()
    }
}

fn brotli_compress(data: &[u8]) -> io::Result<Vec<u8>> {
    let params = brotli::enc::BrotliEncoderParams {
        quality: BROTLI_QUALITY,
        lgwin: BROTLI_WINDOW,
        ..Default::default()
    };
    let mut out = Vec::with_capacity(data.len() / 6 + 64);
    brotli::BrotliCompress(&mut &data[..], &mut out, &params)?;
    Ok(out)
}

/// O grupo aberto: a foto (em texto), os patches (em texto) e a conta do orçamento.
struct Group {
    start: usize,
    keyframe: Vec<u8>,
    patches: Vec<Vec<u8>>,
    proxy: Proxy,
    keyframe_proxy: u64,
    /// Quantos patches já passaram pelo `proxy`.
    measured: usize,
}

impl Group {
    fn open(start: usize, keyframe: &Value) -> Group {
        let keyframe = serde_json::to_vec(keyframe).unwrap_or_default();
        let mut proxy = Proxy::new();
        let keyframe_proxy = proxy.feed(&keyframe);
        Group {
            start,
            keyframe,
            patches: Vec::new(),
            proxy,
            keyframe_proxy,
            measured: 0,
        }
    }

    /// `over_budget`: o grupo cresceu demais depois do último patch.
    fn over_budget(&mut self) -> bool {
        if self.patches.len() >= MAX_GROUP {
            return true;
        }
        if !self.patches.len().is_multiple_of(CHECK_EVERY) {
            return false;
        }
        let mut total_out = 0;
        for patch in &self.patches[self.measured..] {
            total_out = self.proxy.feed(patch);
        }
        self.measured = self.patches.len();
        total_out.saturating_sub(self.keyframe_proxy) > BUDGET_MULTIPLE * self.keyframe_proxy
    }

    /// O texto do grupo: `{"start":S,"keyframe":{...},"patches":[[...],...]}`.
    fn text(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(
            self.keyframe.len() + self.patches.iter().map(|p| p.len() + 1).sum::<usize>() + 64,
        );
        out.extend_from_slice(format!(r#"{{"start":{},"keyframe":"#, self.start).as_bytes());
        out.extend_from_slice(&self.keyframe);
        out.extend_from_slice(br#","patches":["#);
        for (i, patch) in self.patches.iter().enumerate() {
            if i > 0 {
                out.push(b',');
            }
            out.extend_from_slice(patch);
        }
        out.extend_from_slice(b"]}");
        out
    }
}

/// Escreve o grupo no diretório e devolve `(início, tamanho no disco)`.
fn flush(dir: &Path, group: &Group) -> Result<(GroupRef, u64), BakeError> {
    let packed = brotli_compress(&group.text())?;
    fs::write(dir.join(group_name(group.start)), &packed)?;
    Ok((
        GroupRef {
            start: group.start,
            count: group.patches.len() + 1,
        },
        packed.len() as u64,
    ))
}

/// Refaz a partida do começo ao fim (sem visão): o vencedor e se o log se refaz. É o portão do 409:
/// uma partida sem vencedor não gasta o bake.
fn replays_to_the_end(
    setup: &replay::Setup,
    live: &[&serde_json::Value],
    board: Board,
    heroes: &[HeroDef],
) -> Result<bool, BakeError> {
    let mut game =
        replay::build(setup, board, heroes, GameOptions { undo: true }, 0).map_err(|e| {
            BakeError::Drift {
                at: 0,
                error: e.to_string(),
            }
        })?;
    for (applied, record) in live.iter().enumerate() {
        replay::apply(&mut game, record).map_err(|e| BakeError::Drift {
            at: applied,
            error: e.to_string(),
        })?;
        let _ = game.st.take_events();
    }
    Ok(replays::has_winner(&game.st))
}

/// `bake_replay_share`: refaz o log, assa cada posição e publica o link. Os `ov_rewind` saem antes
/// (`effective_indices`): os índices do compartilhamento são os da linha do tempo que valeu, e uma
/// decisão que a mesa votou para desfazer nunca é refeita.
pub fn bake(
    root: &Path,
    game_id: &str,
    loaded: &Loaded,
    board: Board,
    heroes: &[HeroDef],
) -> Result<String, BakeError> {
    let setup = &loaded.log.setup;
    let all = &loaded.log.decisions;
    let live_indices = replay::effective_indices(all, all.len()).map_err(|e| BakeError::Drift {
        at: 0,
        error: e.to_string(),
    })?;
    let decisions: Vec<&Value> = live_indices.iter().map(|i| &all[*i]).collect();
    let total = decisions.len();

    if !replays_to_the_end(setup, &decisions, board.clone(), heroes)? {
        return Err(BakeError::Unfinished);
    }

    let token = ids::urlsafe_token()?;
    fs::create_dir_all(root)?;
    let staging = root.join(format!(".{token}.baking"));
    fs::create_dir(&staging)?;
    let baked = bake_into(&staging, &decisions, setup, board, heroes, total).and_then(
        |(groups, size_bytes)| {
            publish(
                root, &staging, &token, game_id, loaded, &decisions, groups, size_bytes,
            )
        },
    );
    if baked.is_err() {
        // O diretório de passagem é nosso (o nome leva o token que acabamos de sortear).
        let _ = fs::remove_dir_all(&staging);
    }
    baked.map(|()| token)
}

/// Todas as posições, na ordem, em grupos dentro de `dir`.
fn bake_into(
    dir: &Path,
    decisions: &[&Value],
    setup: &replay::Setup,
    board: Board,
    heroes: &[HeroDef],
    total: usize,
) -> Result<(Vec<GroupRef>, u64), BakeError> {
    let mut game =
        replay::build(setup, board, heroes, GameOptions { undo: true }, 0).map_err(|e| {
            BakeError::Drift {
                at: 0,
                error: e.to_string(),
            }
        })?;
    let mut groups = Vec::new();
    let mut size_bytes = 0u64;
    let mut previous =
        replays::state_body(&game.game, &game.st, 0, total, setup.time_control.as_ref());
    let mut group = Group::open(0, &previous);
    for index in 1..=total {
        // Um só passeio para a frente: nenhuma posição é refeita da semente.
        replay::apply(&mut game, decisions[index - 1]).map_err(|e| BakeError::Drift {
            at: index - 1,
            error: e.to_string(),
        })?;
        let _ = game.st.take_events();
        let body = replays::state_body(
            &game.game,
            &game.st,
            index,
            total,
            setup.time_control.as_ref(),
        );
        group.patches.push(make_patch(&previous, &body));
        previous = body;
        if group.over_budget() {
            // O patch que estourou o orçamento sai, e a posição dele abre o próximo grupo: nenhuma
            // posição fica sem grupo.
            group.patches.pop();
            let (reference, bytes) = flush(dir, &group)?;
            groups.push(reference);
            size_bytes += bytes;
            group = Group::open(index, &previous);
        }
    }
    let (reference, bytes) = flush(dir, &group)?;
    groups.push(reference);
    size_bytes += bytes;
    Ok((groups, size_bytes))
}

#[allow(clippy::too_many_arguments)]
fn publish(
    root: &Path,
    staging: &Path,
    token: &str,
    game_id: &str,
    loaded: &Loaded,
    decisions: &[&Value],
    groups: Vec<GroupRef>,
    size_bytes: u64,
) -> Result<(), BakeError> {
    let summaries: Vec<Value> = decisions
        .iter()
        .enumerate()
        .map(|(i, d)| replays::decision_summary(i, d))
        .collect();
    let setup = raw(&loaded.header);
    let meta = Meta {
        token: token.to_string(),
        game_id: game_id.to_string(),
        setup,
        decisions: raw(&summaries),
        total_decisions: decisions.len(),
        engine: Some(
            loaded
                .header
                .get("engine")
                .map_or_else(|| raw(&Value::Null), ToOwned::to_owned),
        ),
        created_at: Some(crate::store::now_secs()),
        format: SHARE_FORMAT,
        groups,
        size_bytes,
    };
    let text = serde_json::to_string(&meta).map_err(|e| BakeError::Io(e.to_string()))?;
    fs::write(staging.join("meta.json"), text)?;
    // O índice vai antes da troca de nome, como o Python: quem procura não acha o link pela metade
    // (o portão do bake esconde esta janela), e um bake que morre aqui deixa um índice velho que a
    // consulta conserta.
    write_game_index(root, game_id, token)?;
    if let Err(e) = fs::rename(staging, root.join(token)) {
        remove_game_index(root, game_id, token);
        return Err(e.into());
    }
    Ok(())
}

// ---- Servir ---------------------------------------------------------------------------------------

/// O corpo de um grupo e o `Content-Encoding` dele: quem aceita brotli recebe os bytes assados
/// como estão; os outros, um gzip feito na hora (nenhum navegador de hoje cai aqui).
pub fn read_group(
    root: &Path,
    token: &str,
    start: usize,
    accepts_brotli: bool,
) -> Option<(Vec<u8>, &'static str)> {
    let stored = fs::read(share_dir(root, token)?.join(group_name(start))).ok()?;
    if accepts_brotli {
        return Some((stored, "br"));
    }
    let mut plain = Vec::with_capacity(stored.len() * 8);
    brotli::BrotliDecompress(&mut &stored[..], &mut plain).ok()?;
    let mut gz = GzEncoder::new(
        Vec::with_capacity(plain.len() / 6),
        Compression::new(GZIP_FALLBACK_LEVEL),
    );
    gz.write_all(&plain).ok()?;
    Some((gz.finish().ok()?, "gzip"))
}

/// Uma posição de um compartilhamento de antes dos grupos: o gzip dela, como está.
pub fn read_position(root: &Path, token: &str, index: usize) -> Option<Vec<u8>> {
    fs::read(share_dir(root, token)?.join(format!("{index:03}.json.gz"))).ok()
}

// O mesmo aplicador de patch do teste de integração (`tests/share.rs`).
#[cfg(test)]
#[path = "../tests/support/patch.rs"]
mod patch;

#[cfg(test)]
mod tests {
    use super::patch::apply_patch;
    use super::*;

    fn patched(left: &Value, right: &Value) -> Value {
        let patch: Vec<Value> = serde_json::from_slice(&make_patch(left, right)).unwrap();
        let mut doc = left.clone();
        apply_patch(&mut doc, &patch);
        doc
    }

    #[test]
    fn a_patch_takes_the_left_document_to_the_right_one() {
        let cases = [
            (
                json!({"a": 1, "b": [1, 2, 3]}),
                json!({"a": 2, "b": [1, 2]}),
            ),
            (json!({"a": [1, 2]}), json!({"a": [1, 2, {"x": null}, 4]})),
            (
                json!({"a": {"b": 1}, "c": 2}),
                json!({"a": {"b": 1, "d": [ ]}}),
            ),
            (
                json!({"a/b": 1, "c~d": {"e": 2}}),
                json!({"a/b": 2, "c~d": {"e": 3}}),
            ),
            (
                json!({"k": [[1, 2], [3]]}),
                json!({"k": [[1], [3, 4, 5], []]}),
            ),
            (json!({"k": 1}), json!({"k": "um", "z": {"y": [1]}})),
            (json!({"k": [1, 2, 3, 4, 5]}), json!({"k": [1]})),
            (json!({"k": 1.0}), json!({"k": 1})),
            (json!({"same": {"x": [1]}}), json!({"same": {"x": [1]}})),
        ];
        for (left, right) in cases {
            assert_eq!(patched(&left, &right), right, "{left} -> {right}");
        }
        assert_eq!(make_patch(&json!({"a": 1}), &json!({"a": 1})), b"[]");
    }

    #[test]
    fn a_patch_escapes_the_keys_in_the_pointer() {
        let patch = make_patch(&json!({"a/b": {"c~d": 1}}), &json!({"a/b": {"c~d": 2}}));
        assert_eq!(
            String::from_utf8(patch).unwrap(),
            r#"[{"op":"replace","path":"/a~1b/c~0d","value":2}]"#
        );
    }

    #[test]
    fn a_group_closes_at_the_cap_and_whatever_it_holds_replays() {
        let mut group = Group::open(10, &json!({"n": 0}));
        for i in 0..MAX_GROUP {
            group
                .patches
                .push(make_patch(&json!({"n": i}), &json!({"n": i + 1})));
        }
        assert!(group.over_budget());
        let text: Value = serde_json::from_slice(&group.text()).unwrap();
        assert_eq!(text["start"], 10);
        assert_eq!(text["keyframe"], json!({"n": 0}));
        assert_eq!(text["patches"].as_array().unwrap().len(), MAX_GROUP);
    }

    #[test]
    fn tokens_that_are_not_urlsafe_never_become_paths() {
        assert!(token_ok("AbC-_123"));
        for bad in ["", "a/b", "..", "a b", "a.b", "é"] {
            assert!(!token_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn the_game_index_is_found_after_baking_and_forgotten_after_revoking() {
        let dir = std::env::temp_dir().join(format!("goa2-shares-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let meta = |token: &str, game: &str| {
            let d = dir.join(token);
            fs::create_dir_all(&d).unwrap();
            let text = serde_json::to_string(&json!({
                "token": token, "game_id": game, "setup": {}, "decisions": [],
                "total_decisions": 0, "created_at": 1.0, "format": 2, "groups": [], "size_bytes": 0,
            }))
            .unwrap();
            fs::write(d.join("meta.json"), text).unwrap();
        };
        // Um link que nenhum índice conhece (assado por outro servidor): a primeira consulta o acha.
        meta("tokenA", "game1");
        assert_eq!(share_for_game(&dir, "game1").as_deref(), Some("tokenA"));
        assert!(dir.join(GAME_INDEX_DIR).join(GAME_INDEX_READY).is_file());
        assert_eq!(share_for_game(&dir, "game2"), None);
        // Revogar apaga o diretório e o índice.
        assert_eq!(list(&dir).len(), 1);
        assert!(revoke(&dir, "tokenA"));
        assert!(!revoke(&dir, "tokenA"));
        assert!(!revoke(&dir, "../etc"));
        assert_eq!(share_for_game(&dir, "game1"), None);
        assert!(list(&dir).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
