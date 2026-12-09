//! Relatórios de bug em arquivo, ligados a um momento do replay (`goa2/server/bug_reports.py`).
//!
//! Um arquivo JSON por relatório em `bug_reports/<id>.json` (`GOA2_BUG_REPORT_DIR`), o mesmo
//! formato do Python: os dois servidores leem os relatórios um do outro. O relatório guarda
//! `decision_index`, o número de decisões que o log tinha quando ele foi enviado, que é a posição do
//! visualizador (`GET /replays/{id}/state?decision=N`).
//!
//! **Teto.** O Python só limita 10 por partida e não limita o tamanho. Aqui o corpo do pedido, o
//! título (120 caracteres) e a descrição (4.000) têm teto, e o servidor todo tem um teto de
//! relatórios (`GOA2_MAX_BUG_REPORTS`): sem ele, quem tem o token de uma partida enche o disco do
//! Raspberry com relatórios.

use crate::ids;
use goa2::engine::replay::is_decision;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io::{self, BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Relatórios por partida (`MAX_REPORTS_PER_GAME`).
pub const MAX_PER_GAME: usize = 10;
/// `DECISION_INDEX_VERSION`: o `decision_index` é a posição do cursor, não a contagem de linhas.
const DECISION_INDEX_VERSION: u32 = 1;

pub const TITLE_MAX_CHARS: usize = 120;
pub const DESCRIPTION_MAX_CHARS: usize = 4000;

/// Um relatório, com as chaves na ordem do arquivo do Python.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Report {
    pub id: String,
    pub game_id: String,
    pub title: String,
    pub description: String,
    pub reporter_hero: Option<String>,
    pub decision_index: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision_index_version: Option<u32>,
    pub round: u32,
    pub turn: u32,
    pub status: String,
    pub created_at: f64,
    pub resolved_at: Option<f64>,
}

impl Report {
    /// O `BugReportResponse`: o relatório sem `decision_index_version`.
    pub fn response(&self) -> Value {
        json!({
            "id": self.id,
            "game_id": self.game_id,
            "title": self.title,
            "description": self.description,
            "reporter_hero": self.reporter_hero,
            "decision_index": self.decision_index,
            "round": self.round,
            "turn": self.turn,
            "status": self.status,
            "created_at": self.created_at,
            "resolved_at": self.resolved_at,
        })
    }
}

/// O id vira nome de arquivo: o Python recusa `/`, `\` e o que começa com `.`.
fn path_of(dir: &Path, id: &str) -> Option<PathBuf> {
    (!id.is_empty() && !id.contains(['/', '\\', '\0']) && !id.starts_with('.'))
        .then(|| dir.join(format!("{id}.json")))
}

fn write(dir: &Path, report: &Report) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.json", report.id));
    let tmp = path.with_extension("json.tmp");
    let text = serde_json::to_string_pretty(report).map_err(io::Error::other)?;
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })
}

/// `_count_replay_decisions(game_id, legacy_index=...)`: traduz a contagem antiga de linhas que
/// não são `setup` para a posição do cursor, pelo próprio prefixo do log. Log que falta, ou curto
/// demais para o índice antigo, não decide nada (`None`): o relatório fica como está.
fn translate_legacy_index(replays: &Path, game_id: &str, legacy: usize) -> Option<usize> {
    if legacy == 0 {
        return Some(0);
    }
    if game_id.contains(['/', '\\', '\0']) || game_id.starts_with('.') {
        return None;
    }
    let file = fs::File::open(replays.join(format!("{game_id}.jsonl"))).ok()?;
    let (mut count, mut non_setup) = (0, 0);
    for line in BufReader::new(file).lines() {
        let line = line.ok()?;
        // Linha em branco ou que não se lê: o Python a pula sem contar.
        let Ok(record) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        count += usize::from(is_decision(&record));
        non_setup += usize::from(record.get("type").and_then(Value::as_str) != Some("setup"));
        if non_setup == legacy {
            return Some(count);
        }
    }
    None
}

/// `_normalize_decision_index`: um relatório gravado antes da `decision_index_version` guarda a
/// contagem de linhas do log, não a posição do cursor; o replay abriria no lugar errado. Corrige
/// na memória (quem grava o relatório de novo, como `set_status`, grava o corrigido).
fn normalize(mut report: Report, replays: Option<&Path>) -> Report {
    if report.decision_index_version.is_some() {
        return report;
    }
    if let (Some(replays), Some(legacy)) = (replays, report.decision_index)
        && let Some(index) = translate_legacy_index(replays, &report.game_id, legacy)
    {
        report.decision_index = Some(index);
        report.decision_index_version = Some(DECISION_INDEX_VERSION);
    }
    report
}

/// Todos, do mais novo para o mais velho. Arquivo que não se lê, ou que não é um relatório, sai da
/// lista. Com `replays` (a pasta dos logs) os relatórios de versões antigas saem corrigidos
/// (`list_reports`); sem ela, como estão.
pub fn list(dir: &Path, replays: Option<&Path>) -> Vec<Report> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<Report> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| fs::read(p).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
        .map(|report| normalize(report, replays))
        .collect();
    found.sort_by(|a, b| b.created_at.total_cmp(&a.created_at));
    found
}

/// Quantos relatórios o disco tem (só os nomes: nada é lido).
pub fn count(dir: &Path) -> usize {
    fs::read_dir(dir).map_or(0, |entries| {
        entries
            .filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x| x == "json"))
            .count()
    })
}

/// Por que um relatório novo não foi aceito.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// A partida já tem `MAX_PER_GAME`.
    GameFull,
    /// O servidor já tem o teto de relatórios.
    ServerFull(usize),
    Io(String),
}

pub struct NewReport<'a> {
    pub game_id: &'a str,
    pub title: &'a str,
    pub description: &'a str,
    pub reporter_hero: Option<String>,
    pub decision_index: Option<usize>,
    pub round: u32,
    pub turn: u32,
}

/// Grava um relatório aberto, depois de conferir os dois tetos.
pub fn create(dir: &Path, max_total: Option<usize>, new: NewReport<'_>) -> Result<Report, Refused> {
    // Um relatório por vez: conferir o teto e gravar não podem correr juntos, ou dois pedidos
    // passariam do teto.
    static GATE: Mutex<()> = Mutex::new(());
    let _one_at_a_time = GATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let existing = list(dir, None);
    if existing.iter().filter(|r| r.game_id == new.game_id).count() >= MAX_PER_GAME {
        return Err(Refused::GameFull);
    }
    // O teto conta os arquivos, não só os que se leem: um arquivo estragado também ocupa disco.
    if let Some(max) = max_total.filter(|max| count(dir) >= *max) {
        return Err(Refused::ServerFull(max));
    }
    // `uuid4().hex[:8]`: oito dígitos hexadecimais sorteados.
    let id = ids::uuid4()
        .map(|n| format!("br_{}", &ids::hex(n)[..8]))
        .map_err(|e| Refused::Io(e.to_string()))?;
    let report = Report {
        id,
        game_id: new.game_id.to_string(),
        title: new.title.to_string(),
        description: new.description.to_string(),
        reporter_hero: new.reporter_hero,
        decision_index: new.decision_index,
        decision_index_version: Some(DECISION_INDEX_VERSION),
        round: new.round,
        turn: new.turn,
        status: "open".into(),
        created_at: crate::store::now_secs(),
        resolved_at: None,
    };
    write(dir, &report).map_err(|e| Refused::Io(e.to_string()))?;
    Ok(report)
}

pub fn load(dir: &Path, id: &str, replays: Option<&Path>) -> Option<Report> {
    let path = path_of(dir, id)?;
    let report = serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    Some(normalize(report, replays))
}

/// `set_status`: `open` ou `resolved` (com a hora). `None` se o relatório não existe.
pub fn set_status(
    dir: &Path,
    id: &str,
    status: &str,
    replays: Option<&Path>,
) -> io::Result<Option<Report>> {
    let Some(mut report) = load(dir, id, replays) else {
        return Ok(None);
    };
    report.status = status.to_string();
    report.resolved_at = (status == "resolved").then(crate::store::now_secs);
    write(dir, &report)?;
    Ok(Some(report))
}

pub fn delete(dir: &Path, id: &str) -> bool {
    path_of(dir, id).is_some_and(|p| p.is_file() && fs::remove_file(p).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new<'a>(game: &'a str, title: &'a str) -> NewReport<'a> {
        NewReport {
            game_id: game,
            title,
            description: "d",
            reporter_hero: Some("hero_arien".into()),
            decision_index: Some(12),
            round: 2,
            turn: 3,
        }
    }

    #[test]
    fn reports_are_capped_per_game_and_per_server_and_survive_status_changes() {
        let dir = std::env::temp_dir().join(format!("goa2-bugs-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let first = create(&dir, Some(12), new("g1", "um")).unwrap();
        assert!(first.id.starts_with("br_") && first.id.len() == 11);
        assert_eq!(first.status, "open");
        // O `f64` do `serde_json` pode voltar com 1 ULP de diferença: a hora não entra na igualdade.
        let loaded = load(&dir, &first.id, None).unwrap();
        assert!((loaded.created_at - first.created_at).abs() < 1e-3);
        assert_eq!(
            Report {
                created_at: 0.0,
                ..loaded
            },
            Report {
                created_at: 0.0,
                ..first.clone()
            }
        );
        for i in 1..MAX_PER_GAME {
            create(&dir, Some(12), new("g1", &format!("t{i}"))).unwrap();
        }
        assert_eq!(
            create(&dir, Some(12), new("g1", "x")),
            Err(Refused::GameFull)
        );
        // Outra partida ainda cabe até o teto do servidor.
        create(&dir, Some(12), new("g2", "a")).unwrap();
        create(&dir, Some(12), new("g2", "b")).unwrap();
        assert_eq!(
            create(&dir, Some(12), new("g2", "c")),
            Err(Refused::ServerFull(12))
        );
        assert_eq!(create(&dir, None, new("g2", "c")).unwrap().game_id, "g2");

        let done = set_status(&dir, &first.id, "resolved", None)
            .unwrap()
            .unwrap();
        assert_eq!(done.status, "resolved");
        assert!(done.resolved_at.is_some());
        let reopened = set_status(&dir, &first.id, "open", None).unwrap().unwrap();
        assert_eq!(reopened.resolved_at, None);
        assert!(set_status(&dir, "br_nope", "open", None).unwrap().is_none());
        assert_eq!(list(&dir, None).len(), 13);
        assert!(delete(&dir, &first.id));
        assert!(!delete(&dir, &first.id));
        assert!(!delete(&dir, "../x"));
        assert!(load(&dir, ".hidden", None).is_none());
        // O arquivo é o do Python: as chaves na ordem dele.
        let text =
            fs::read_to_string(dir.join(format!("{}.json", list(&dir, None)[0].id))).unwrap();
        let keys: Vec<&str> = text
            .lines()
            .filter(|l| l.starts_with("  \""))
            .filter_map(|l| l.trim().split('"').nth(1))
            .collect();
        assert_eq!(
            keys,
            [
                "id",
                "game_id",
                "title",
                "description",
                "reporter_hero",
                "decision_index",
                "decision_index_version",
                "round",
                "turn",
                "status",
                "created_at",
                "resolved_at"
            ]
        );
        let _ = fs::remove_dir_all(&dir);
    }
    /// Um relatório de antes da `decision_index_version` guardava a contagem de linhas que não são
    /// `setup` (telemetria do relógio inclusive); a posição do cursor é a contagem de decisões do
    /// mesmo prefixo do log.
    #[test]
    fn a_legacy_report_gets_the_cursor_index_of_its_log_prefix() {
        let root = std::env::temp_dir().join(format!("goa2-bugs-legacy-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let (reports, replays) = (root.join("reports"), root.join("replays"));
        fs::create_dir_all(&reports).unwrap();
        fs::create_dir_all(&replays).unwrap();
        fs::write(
            replays.join("g1.jsonl"),
            "{\"type\":\"setup\"}\n{\"type\":\"commit\"}\n\nnot json\n{\"type\":\"clock\"}\n{\"type\":\"input\"}\n",
        )
        .unwrap();
        let old = |id: &str, game: &str, index: Value| {
            let report = json!({
                "id": id, "game_id": game, "title": "t", "description": "", "reporter_hero": null,
                "decision_index": index, "round": 1, "turn": 1, "status": "open",
                "created_at": 1.0, "resolved_at": null,
            });
            fs::write(reports.join(format!("{id}.json")), report.to_string()).unwrap();
        };
        // commit, clock e input contam 1, 2 e 3 linhas; o relógio não é uma decisão.
        old("br_a", "g1", json!(1));
        old("br_b", "g1", json!(2));
        old("br_c", "g1", json!(3));
        old("br_zero", "g1", json!(0));
        old("br_short", "g1", json!(9));
        old("br_nolog", "g2", json!(2));
        old("br_null", "g1", Value::Null);
        let index = |id: &str| load(&reports, id, Some(&replays)).unwrap().decision_index;
        assert_eq!(
            ["br_a", "br_b", "br_c", "br_zero"].map(index),
            [Some(1), Some(1), Some(2), Some(0)]
        );
        // Sem como saber (log curto, sem log, sem índice, sem a pasta): fica como está.
        assert_eq!(["br_short", "br_nolog"].map(index), [Some(9), Some(2)]);
        assert_eq!(index("br_null"), None);
        let raw = load(&reports, "br_b", None).unwrap();
        assert_eq!(
            (raw.decision_index, raw.decision_index_version),
            (Some(2), None)
        );
        // Uma vez corrigido e gravado (`set_status`), o relatório não é traduzido de novo.
        let saved = set_status(&reports, "br_c", "resolved", Some(&replays))
            .unwrap()
            .unwrap();
        assert_eq!(saved.decision_index_version, Some(DECISION_INDEX_VERSION));
        fs::remove_file(replays.join("g1.jsonl")).unwrap();
        assert_eq!(
            load(&reports, "br_c", Some(&replays))
                .unwrap()
                .decision_index,
            Some(2)
        );
        let listed = list(&reports, Some(&replays));
        assert_eq!(listed.len(), 7);
        let _ = fs::remove_dir_all(&root);
    }
}
