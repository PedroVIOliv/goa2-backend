//! A folha: a nota que a busca dá à posição onde a continuação de 2 rodadas parou.
//!
//! Este é o **único ponto** onde a nota entra na busca: a busca chama `Leaf::value` uma vez por
//! simulação que não acabou o jogo, e o resto (a descida, a expansão, a retropropagação) não sabe
//! de onde ela vem. Três casos:
//!
//! - `Material`: a folha do bot de referência, `tanh(material_público / 5)` (`HeuristicLeafEvaluator`
//!   do Python): vidas, ouro e lacaios no tabuleiro, sem rede;
//! - `Recorded`: as notas que o Python gravou, devolvidas na ordem em que a busca as pede. É a
//!   prova 2 do desenho (a busca com a folha da rede, sem a rede): se a busca e a regra de bolso
//!   estão certas, a busca pede as mesmas folhas na mesma ordem e chega às mesmas estatísticas;
//! - o **híbrido** (a regra de bolso joga até a fronteira estável e a rede dá a nota,
//!   `HybridLeaf`) é o B9: entra implementando `Leaf` e nada mais na busca muda.
//!
//! A nota é de quem busca (`at.perspective`), em [-1, 1]; a busca a vira em recompensa em [0, 1]
//! (`0.5 * (v + 1)`).

use super::SearchError;
use super::engine::Decision;
use goa2::domain::board::{MinionType, Team};
use goa2::domain::state::{EntityKind, Game, State};

/// Onde a busca parou e para quem avalia.
#[derive(Copy, Clone, Debug)]
pub struct LeafAt<'a> {
    pub game: &'a Game,
    /// A posição da folha (nunca terminal: o fim de jogo vale 0 ou 1 sem folha).
    pub st: &'a State,
    /// O time que busca: o valor é dele.
    pub perspective: Team,
    /// O herói dono da raiz (`root_viewer_id`): de quem é a visão que a nota pode usar.
    pub root_viewer: u8,
    /// O herói dono da decisão em que a continuação parou (`current_owner_id`).
    pub owner: u8,
    /// A decisão em que a continuação parou: nunca `Over` (o fim de jogo vale 0 ou 1 sem folha).
    pub decision: Decision,
}

/// Quem dá a nota da folha.
pub trait Leaf {
    /// A nota da posição, em [-1, 1], do ponto de vista de `at.perspective`.
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError>;

    /// A folha de um trabalhador da busca paralela recomeça a cada decisão: no Python ela viaja
    /// por `pickle` com a decisão e nasce de novo no processo (`ArtifactHybridLeaf.__setstate__`),
    /// com a regra de bolso dela na semente. A folha que não guarda nada entre as decisões não faz
    /// nada.
    fn restart(&mut self) {}
}

/// `public_material` (`public_consequence.py`): a diferença de vidas, mais 0,1 por ouro e 0,25 por
/// valor de lacaio no tabuleiro (pesado vale 4, os outros 2), do ponto de vista de `perspective`.
pub fn public_material(game: &Game, st: &State, perspective: Team) -> f64 {
    let (us, them) = (perspective.index(), perspective.other().index());
    // As somas são de inteiros (`sum` do Python), depois a conta de ponto flutuante na ordem dele.
    let mut score = f64::from(i32::from(st.lives[us]) - i32::from(st.lives[them]));
    let mut gold = [0i32; 2];
    for (g, h) in game.heroes.iter().zip(st.heroes.iter()) {
        gold[g.team.index()] += i32::from(h.gold);
    }
    score += 0.1 * f64::from(gold[us] - gold[them]);
    let mut minions = [0i32; 2];
    for (team, list) in st.minions.iter().enumerate() {
        for &m in list {
            if st.pos[m as usize].is_none() {
                continue;
            }
            if let EntityKind::Minion { kind, .. } = st.entities[m as usize].kind {
                minions[team] += if kind == MinionType::Heavy { 4 } else { 2 };
            }
        }
    }
    score += 0.25 * f64::from(minions[us] - minions[them]);
    score
}

/// A nota de material: `HeuristicLeafEvaluator.evaluate`.
#[derive(Copy, Clone, Debug, Default)]
pub struct Material;

impl Leaf for Material {
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        if let Some(winner) = at.st.winner {
            return Ok(if winner == at.perspective { 1.0 } else { -1.0 });
        }
        Ok((public_material(at.game, at.st, at.perspective) / 5.0).tanh())
    }
}

/// As notas gravadas, na ordem em que a busca as pede.
#[derive(Clone, Debug, Default)]
pub struct Recorded {
    notes: Vec<f64>,
    next: usize,
}

impl Recorded {
    /// Troca as notas (as de uma simulação, ou as de uma decisão inteira).
    pub fn load(&mut self, notes: impl IntoIterator<Item = f64>) {
        self.notes.clear();
        self.notes.extend(notes);
        self.next = 0;
    }

    /// Quantas notas ainda não foram pedidas.
    pub fn left(&self) -> usize {
        self.notes.len() - self.next
    }
}

impl Leaf for Recorded {
    fn value(&mut self, _at: &LeafAt<'_>) -> Result<f64, SearchError> {
        let note = self
            .notes
            .get(self.next)
            .copied()
            .ok_or(SearchError::Leaf("the recorded leaf notes ran out"))?;
        self.next += 1;
        Ok(note)
    }
}
