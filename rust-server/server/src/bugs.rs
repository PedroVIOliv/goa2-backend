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
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::fs;
use std::io;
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

/// Todos, do mais novo para o mais velho. Arquivo que não se lê, ou que não é um relatório, sai da
/// lista.
pub fn list(dir: &Path) -> Vec<Report> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<Report> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| fs::read(p).ok())
        .filter_map(|bytes| serde_json::from_slice(&bytes).ok())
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
    let existing = list(dir);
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

pub fn load(dir: &Path, id: &str) -> Option<Report> {
    let path = path_of(dir, id)?;
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

/// `set_status`: `open` ou `resolved` (com a hora). `None` se o relatório não existe.
pub fn set_status(dir: &Path, id: &str, status: &str) -> io::Result<Option<Report>> {
    let Some(mut report) = load(dir, id) else {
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
        let loaded = load(&dir, &first.id).unwrap();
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

        let done = set_status(&dir, &first.id, "resolved").unwrap().unwrap();
        assert_eq!(done.status, "resolved");
        assert!(done.resolved_at.is_some());
        let reopened = set_status(&dir, &first.id, "open").unwrap().unwrap();
        assert_eq!(reopened.resolved_at, None);
        assert!(set_status(&dir, "br_nope", "open").unwrap().is_none());
        assert_eq!(list(&dir).len(), 13);
        assert!(delete(&dir, &first.id));
        assert!(!delete(&dir, &first.id));
        assert!(!delete(&dir, "../x"));
        assert!(load(&dir, ".hidden").is_none());
        // O arquivo é o do Python: as chaves na ordem dele.
        let text = fs::read_to_string(dir.join(format!("{}.json", list(&dir)[0].id))).unwrap();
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
}
