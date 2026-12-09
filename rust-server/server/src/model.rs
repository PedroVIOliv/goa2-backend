//! A rede do servidor ao vivo (B11b): `GOA2_HYBRID_VALUE_MODEL`, a folha hybrid do `ismcts`.
//!
//! # `GOA2_HYBRID_VALUE_MODEL=caminho:digest`
//!
//! O formato é o do Python (`bot_factory.py`: `path, _, digest = valor.rpartition(":")`), e o
//! `caminho` é **a pasta do artefato** do modelo (`runs/gen1/h3-b-model`): a mesma variável serve
//! aos dois servidores. O Python lê `weights.pt` com o PyTorch; o Rust não lê pickle, lê **o mesmo
//! modelo convertido** (`tools/conferencia/bot/exportar_rede.py`) num arquivo **ao lado da pasta**
//! (`runs/gen1/h3-b-model.goa2net`), fora dela: o carregador do Python recusa a pasta do artefato
//! com qualquer arquivo a mais.
//!
//! O que se confere ao subir (o Python confere o digest com o carregador do PyTorch; aqui a cadeia é):
//! 1. `manifest.json` tem de ser de um `GEN1_POLICY_STABLE_VALUE` e o `model_digest` dele tem de
//!    ser o `digest` da variável;
//! 2. `decision_schema.json` e `stable_value_schema.json` da pasta têm de bater com o sha256 e o
//!    tamanho do manifesto (são eles que o tradutor lê) e os digests dos esquemas, com os da rede;
//! 3. o `.goa2net` tem de ter sido exportado desse modelo: o `model_digest` e o sha256 do
//!    `weights.pt` que ele guarda são os do manifesto (o exportador só exporta depois de o
//!    carregador do PyTorch ter conferido o digest executável do artefato). Se a pasta tem o
//!    `weights.pt`, ele também é conferido contra o manifesto.
//!
//! **Qualquer falha recusa subir** (`Registry::new` devolve o motivo e o processo sai com erro):
//! um servidor configurado para jogar com a rede e jogando com a folha de material, sem ninguém
//! ver, é pior que um servidor que não sobe. O Python sobe e deixa cada decisão cair para a regra
//! de bolso; o Rust, que é a referência do bot desde 09/12, não copia isso.
//!
//! # Escopo
//!
//! A rede foi treinada num mapa e num tipo de partida: `forgotten_island`, `LONG`, com os heróis do
//! manifesto (`_gen1_requirements` do Python). Numa partida fora disso o `ismcts` joga com a folha
//! de material (o do Python levanta `ArtifactError` em cada folha e cai para a regra de bolso a cada
//! decisão). A escolha é feita ao montar o agente do herói.
//!
//! # Memória
//!
//! Os pesos (3,4 MB) carregam uma vez por processo e são compartilhados por referência entre
//! partidas e threads; o rascunho (`NetValue`) é emprestado de um pool e o total é limitado pelas
//! threads de busca que rodam ao mesmo tempo (`NetPool`).

use goa2::domain::state::{Game, GameType};
use goa2_bot::net::Net;
use goa2_bot::search::NetPool;
use goa2_bot::tensor::schema::Schemas;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// O teto de entrada da folha no servidor (registros e ligações de uma posição): a proposta do B9
/// para o Pi, cerca de 5,5 MiB de rascunho por thread de busca. O Python não tem teto.
pub const DEFAULT_CEILING: (usize, usize) = (2048, 12_288);

/// O tipo de artefato que a folha hybrid lê.
const GEN1_KIND: &str = "GEN1_POLICY_STABLE_VALUE";

/// O escopo do `_gen1_requirements`: o único mapa e tipo de partida que a folha hybrid avalia.
const SCOPE_MAP: &str = "forgotten_island";

/// O modelo da folha hybrid, carregado: os pesos e as `NetValue` emprestáveis.
pub struct HybridModel {
    pool: Arc<NetPool>,
    digest: String,
    heroes: HashSet<String>,
}

/// `path, _, digest = spec.rpartition(":")`.
fn split_spec(spec: &str) -> (&str, &str) {
    match spec.rfind(':') {
        Some(at) => (&spec[..at], &spec[at + 1..]),
        None => ("", spec),
    }
}

/// O arquivo de pesos convertido: ao lado da pasta do artefato, com `.goa2net` no nome.
pub fn weights_file(dir: &Path) -> PathBuf {
    match dir.file_name() {
        // Também com a barra no fim (`Path::new("a/b/")` é `a/b`).
        Some(name) => {
            let mut converted = name.to_owned();
            converted.push(".goa2net");
            dir.with_file_name(converted)
        }
        None => dir.join("model.goa2net"),
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))
}

/// `files.<name>` do manifesto: o sha256 e o tamanho que o arquivo tem de ter.
fn manifest_file<'a>(manifest: &'a Value, name: &str) -> Result<(&'a str, u64), String> {
    let record = manifest
        .get("files")
        .and_then(|f| f.get(name))
        .ok_or_else(|| format!("the manifest does not list {name}"))?;
    match (
        record.get("sha256").and_then(Value::as_str),
        record.get("length").and_then(Value::as_u64),
    ) {
        (Some(sha), Some(length)) => Ok((sha, length)),
        _ => Err(format!("the manifest entry for {name} is malformed")),
    }
}

/// Lê `name` da pasta e confere o sha256 e o tamanho do manifesto.
fn checked_file(dir: &Path, manifest: &Value, name: &str) -> Result<Vec<u8>, String> {
    let (sha, length) = manifest_file(manifest, name)?;
    let bytes = read(&dir.join(name))?;
    if bytes.len() as u64 != length || sha256_hex(&bytes) != sha {
        return Err(format!(
            "artifact file integrity hash or length mismatch: {name}"
        ));
    }
    Ok(bytes)
}

impl HybridModel {
    /// Carrega e confere (ver o topo do módulo). `Err` é o motivo, no formato de uma linha de log.
    pub fn load(spec: &str, ceiling: Option<(usize, usize)>) -> Result<HybridModel, String> {
        let (path, digest) = split_spec(spec);
        if path.is_empty() {
            return Err(format!(
                "GOA2_HYBRID_VALUE_MODEL must be 'path:digest', got {spec:?}"
            ));
        }
        let dir = Path::new(path);
        let manifest: Value = serde_json::from_slice(&read(&dir.join("manifest.json"))?)
            .map_err(|e| format!("invalid artifact manifest: {e}"))?;
        if manifest.get("artifact_kind").and_then(Value::as_str) != Some(GEN1_KIND) {
            return Err(format!("{path} is not a {GEN1_KIND} artifact"));
        }
        let manifest_digest = manifest.get("model_digest").and_then(Value::as_str);
        if manifest_digest != Some(digest) {
            return Err(format!("model digest mismatch for {path}"));
        }
        let decision = checked_file(dir, &manifest, "decision_schema.json")?;
        let value = checked_file(dir, &manifest, "stable_value_schema.json")?;
        let schemas = Schemas::from_json(&utf8(&decision)?, &utf8(&value)?)
            .map_err(|e| format!("the tensor schemas do not load: {e}"))?;

        let weights = weights_file(dir);
        let net = Net::load(&weights).map_err(|e| {
            format!(
                "{e}; the weights come from the converted file {} (tools/conferencia/bot/exportar_rede.py)",
                weights.display()
            )
        })?;
        let source = net.source();
        let (weights_sha, weights_length) = manifest_file(&manifest, "weights.pt")?;
        // O `weights.pt` original não é lido (a rede vem do convertido), mas, se a pasta o tem
        // (a do Python tem), tem de ser o do manifesto: o Python o confere sempre.
        if dir.join("weights.pt").exists() {
            checked_file(dir, &manifest, "weights.pt")?;
        }
        if source.model_digest != digest
            || source.weights_pt_sha256 != weights_sha
            || source.weights_pt_length != weights_length
        {
            return Err(format!(
                "{} was not exported from the artifact {path} (digest {})",
                weights.display(),
                source.model_digest
            ));
        }
        let heroes = manifest
            .get("supported_heroes")
            .and_then(Value::as_array)
            .map(|list| {
                list.iter()
                    .filter_map(|h| h.as_str().map(str::to_string))
                    .collect::<HashSet<_>>()
            })
            .filter(|set| !set.is_empty())
            .ok_or("the manifest has no supported heroes")?;
        let pool = NetPool::new(Arc::new(net), schemas, ceiling)
            .map_err(|e| format!("the net does not match its schemas: {e}"))?;
        Ok(HybridModel {
            pool: Arc::new(pool),
            digest: digest.to_string(),
            heroes,
        })
    }

    pub fn pool(&self) -> &Arc<NetPool> {
        &self.pool
    }

    pub fn digest(&self) -> &str {
        &self.digest
    }

    /// O escopo do `_gen1_requirements` do Python: mapa `forgotten_island`, tipo `LONG` e heróis do
    /// manifesto. Fora dele cada folha do Python levanta `ArtifactError`.
    pub fn scope(&self, game: &Game) -> Result<(), String> {
        if game.board.map_id != SCOPE_MAP {
            return Err(format!(
                "observation map does not match runtime requirements ({} is not {SCOPE_MAP})",
                game.board.map_id
            ));
        }
        if game.game_type != GameType::Long {
            return Err(
                "observation game type does not match runtime requirements (not LONG)".into(),
            );
        }
        match game.heroes.iter().find(|h| !self.heroes.contains(&h.name)) {
            Some(hero) => Err(format!(
                "Gen1 runtime has unsupported required hero scope ({})",
                hero.name
            )),
            None => Ok(()),
        }
    }
}

fn utf8(bytes: &[u8]) -> Result<String, String> {
    String::from_utf8(bytes.to_vec()).map_err(|e| format!("not UTF-8: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_spec_splits_like_rpartition() {
        assert_eq!(split_spec("a/b:c"), ("a/b", "c"));
        assert_eq!(split_spec("a:b:c"), ("a:b", "c"));
        assert_eq!(split_spec("solo"), ("", "solo"));
    }

    #[test]
    fn the_weights_file_sits_beside_the_artifact_directory() {
        assert_eq!(
            weights_file(Path::new("runs/gen1/h3-b-model")),
            PathBuf::from("runs/gen1/h3-b-model.goa2net")
        );
        assert_eq!(
            weights_file(Path::new("runs/gen1/h3-b-model/")),
            PathBuf::from("runs/gen1/h3-b-model.goa2net")
        );
        assert_eq!(
            weights_file(Path::new("h3-b-model")),
            PathBuf::from("h3-b-model.goa2net")
        );
    }
}
