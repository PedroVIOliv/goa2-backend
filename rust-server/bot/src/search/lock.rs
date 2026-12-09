//! A trava: o lance que a busca joga a partir das estatísticas da raiz.
//!
//! Referência: `ismcts/engine.py` (`choose_root_action`, `_prior_favourites`, `_normalize_weights`).
//! Sem prior (ou sem `evidence_z`) é o filho mais robusto: mais visitas, depois maior média, depois
//! a ordem de quem chamou. Com os dois, fica a sugestão da regra de bolso, a não ser que o filho de
//! maior média a supere por mais de `z` erros-padrão das duas médias, com as duas opções exploradas
//! ao menos `MIN_VISITS` vezes; aí as opções que a melhor supera claramente caem e o prior escolhe
//! entre as que sobram.
//!
//! Tudo aqui trabalha sobre índices de `legal` (a ordem de quem chamou), nunca sobre as chaves.

use goa2::py::float_sum;

/// O menor número de visitas para a média de uma opção contar como evidência
/// (`_EVIDENCE_MIN_VISITS`).
pub const MIN_VISITS: u32 = 8;
/// A menor diferença de valor (em [0, 1]) que a trava trata como evidência (`_EVIDENCE_FLOOR`).
const EVIDENCE_FLOOR: f64 = 0.02;
/// Deixar morrer o herói quando o favorito é uma defesa que o salva pede o dobro de evidência
/// (`_SAVING_DEFENSE_Z`, `_SAVING_DEFENSE_FLOOR`).
const SAVING_DEFENSE_Z: f64 = 2.0;
const SAVING_DEFENSE_FLOOR: f64 = 0.05;

/// O que a raiz sabe de uma opção: o filho dela.
#[derive(Copy, Clone, Debug, PartialEq)]
pub struct Stat {
    pub visits: u32,
    pub total: f64,
    pub total_sq: f64,
}

impl Stat {
    /// `Node.q`.
    pub fn q(&self) -> f64 {
        if self.visits > 0 {
            self.total / f64::from(self.visits)
        } else {
            0.0
        }
    }

    /// `Node.value_variance`.
    pub fn variance(&self) -> f64 {
        if self.visits == 0 {
            return 0.0;
        }
        let q = self.q();
        f64::max(0.0, self.total_sq / f64::from(self.visits) - q * q)
    }
}

/// `rank`: `(visitas, média)` do filho, `(0, 0.0)` sem filho. Compara como a tupla do Python.
fn better(a: (u32, f64), b: (u32, f64)) -> bool {
    a.0 > b.0 || (a.0 == b.0 && a.1 > b.1)
}

fn rank(stats: &[Option<Stat>], i: usize) -> (u32, f64) {
    stats[i].map_or((0, 0.0), |s| (s.visits, s.q()))
}

/// O primeiro elemento de `from` de maior `rank` (o `max` do Python fica com o primeiro empate).
fn max_by_rank(stats: &[Option<Stat>], from: impl IntoIterator<Item = usize>) -> Option<usize> {
    let mut best: Option<usize> = None;
    for i in from {
        if best.is_none_or(|b| better(rank(stats, i), rank(stats, b))) {
            best = Some(i);
        }
    }
    best
}

/// O filho mais robusto: `max(legal, key=rank)`. Com `legal` vazio, `None`.
pub fn robust(stats: &[Option<Stat>]) -> Option<usize> {
    max_by_rank(stats, 0..stats.len())
}

/// `_prior_favourites`: as opções que o prior nota mais alto (várias quando ele não tem
/// preferência), na ordem de `legal`.
pub fn favourites(priors: &[f64]) -> Vec<usize> {
    let top = priors.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    (0..priors.len())
        .filter(|&i| priors[i] >= top - 1e-9)
        .collect()
}

/// `_normalize_weights`: o softmax das notas, deslocado pela maior, na ordem de `legal`. `None`
/// sem notas ou com soma que não passa de zero. `out` é limpo antes.
pub fn softmax(weights: &[f64], out: &mut Vec<f64>) -> bool {
    out.clear();
    if weights.is_empty() {
        return false;
    }
    let hi = weights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    out.extend(weights.iter().map(|w| (w - hi).exp()));
    // O `sum` do Python (3.12 em diante) é compensado, não a soma da esquerda para a direita.
    let total = float_sum(out.iter().copied());
    if total <= 0.0 {
        out.clear();
        return false;
    }
    for v in out.iter_mut() {
        *v /= total;
    }
    true
}

/// `choose_root_action` com prior e `evidence_z`: o índice do lance jogado. `pass` é o índice da
/// opção "PASS", se o pedido tem uma; `defense` diz que o pedido é de defesa.
pub fn choose(
    stats: &[Option<Stat>],
    priors: &[f64],
    evidence_z: f64,
    defense: bool,
    pass: Option<usize>,
) -> usize {
    let robust_pick = robust(stats).unwrap_or(0);
    // Entre as opções que o prior nota igual ele não tem preferência (a primeira da lista
    // favoreceria a ordem da mão): quem escolhe é a busca.
    let Some(suggested) = max_by_rank(stats, favourites(priors)) else {
        return robust_pick;
    };
    let Some(kept) = stats[suggested].filter(|s| s.visits > 0) else {
        return robust_pick;
    };
    if kept.visits < MIN_VISITS {
        return suggested;
    }
    let explored: Vec<usize> = (0..stats.len())
        .filter(|&i| stats[i].is_some_and(|s| s.visits >= MIN_VISITS))
        .collect();
    // `max(explored, key=q)`: a primeira de maior média.
    let mut best_at = explored[0];
    for &i in &explored[1..] {
        if stats[i].map_or(0.0, |s| s.q()) > stats[best_at].map_or(0.0, |s| s.q()) {
            best_at = i;
        }
    }
    let best = stats[best_at].unwrap_or(kept);
    let clearly_worse = |i: usize, z: f64, floor: f64| {
        let child = stats[i].unwrap_or(best);
        let noise = (best.variance() / f64::from(best.visits)
            + child.variance() / f64::from(child.visits))
        .sqrt();
        // Simulações que acabam todas iguais não medem ruído nenhum; uma diferença minúscula
        // entre duas delas também não é evidência.
        best.q() - child.q() > f64::max(z * noise, floor)
    };
    let saves_the_hero = defense && pass != Some(suggested);
    if saves_the_hero {
        // O favorito salva o herói (um passe seria o favorito se nenhuma carta salvasse): morrer
        // pede a prova mais forte.
        if !clearly_worse(
            suggested,
            SAVING_DEFENSE_Z * evidence_z,
            SAVING_DEFENSE_FLOOR,
        ) {
            return suggested;
        }
    } else if !clearly_worse(suggested, evidence_z, EVIDENCE_FLOOR) {
        return suggested;
    }
    // Cair o favorito não prova que a melhor vença a segunda opção do prior: fica quem a melhor
    // não supera claramente, e o prior escolhe entre elas (depois o `rank`).
    let mut pick: Option<usize> = None;
    for &i in &explored {
        if clearly_worse(i, evidence_z, EVIDENCE_FLOOR) {
            continue;
        }
        let beats = match pick {
            None => true,
            Some(p) => {
                priors[i] > priors[p]
                    || (priors[i] == priors[p] && better(rank(stats, i), rank(stats, p)))
            }
        };
        if beats {
            pick = Some(i);
        }
    }
    pick.unwrap_or(best_at)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stat(visits: u32, mean: f64, spread: f64) -> Option<Stat> {
        // Valores a `mean ± spread` meio a meio: variância `spread²`.
        let total = mean * f64::from(visits);
        let total_sq = (mean * mean + spread * spread) * f64::from(visits);
        Some(Stat {
            visits,
            total,
            total_sq,
        })
    }

    #[test]
    fn robust_is_most_visits_then_mean_then_caller_order() {
        let stats = [
            stat(5, 0.5, 0.0),
            stat(7, 0.4, 0.0),
            stat(7, 0.6, 0.0),
            None,
        ];
        assert_eq!(robust(&stats), Some(2));
        let equal = [stat(4, 0.5, 0.0), stat(4, 0.5, 0.0)];
        assert_eq!(
            robust(&equal),
            Some(0),
            "empate total: a ordem de quem chamou"
        );
        assert_eq!(robust(&[]), None);
    }

    #[test]
    fn favourites_are_all_the_equally_rated_ones() {
        assert_eq!(favourites(&[0.5, 0.5]), [0, 1]);
        assert_eq!(favourites(&[0.2, 0.7, 0.1]), [1]);
        assert_eq!(favourites(&[0.5, 0.5 - 5e-10]), [0, 1], "dentro de 1e-9");
    }

    #[test]
    fn softmax_matches_the_shifted_exponential() {
        let mut out = Vec::new();
        assert!(softmax(&[1.0, 1.0], &mut out));
        assert_eq!(out, [0.5, 0.5]);
        assert!(softmax(&[0.0, -1.0], &mut out));
        let e = (-1.0f64).exp();
        assert_eq!(out[0], 1.0 / (1.0 + e));
        assert!(!softmax(&[], &mut out));
    }

    #[test]
    fn few_visits_keep_the_suggestion() {
        // O favorito (0) tem 7 visitas: a trava nem olha o resto.
        let stats = [stat(7, 0.1, 0.0), stat(30, 0.9, 0.0)];
        assert_eq!(choose(&stats, &[0.8, 0.2], 3.0, false, None), 0);
    }

    #[test]
    fn an_unvisited_favourite_falls_back_to_the_robust_child() {
        let stats = [None, stat(9, 0.5, 0.0)];
        assert_eq!(choose(&stats, &[0.8, 0.2], 3.0, false, None), 1);
    }

    #[test]
    fn clear_evidence_overrules_the_favourite_and_the_prior_picks_among_the_survivors() {
        // 0 (favorito) vale 0,2; 1 vale 0,8; 2 vale 0,79: a diferença de 0,01 fica abaixo do
        // piso de 0,02, então a 2 sobrevive, e o prior a prefere à 1.
        let stats = [stat(10, 0.2, 0.0), stat(10, 0.8, 0.0), stat(10, 0.79, 0.0)];
        let pick = choose(&stats, &[0.6, 0.1, 0.3], 3.0, false, None);
        assert_eq!(
            pick, 2,
            "o prior prefere a 2 entre as que a melhor não supera"
        );
        // Sem a 2 explorada, só a 1 sobra.
        let stats = [stat(10, 0.2, 0.0), stat(10, 0.8, 0.0), None];
        assert_eq!(choose(&stats, &[0.6, 0.1, 0.3], 3.0, false, None), 1);
    }

    #[test]
    fn noise_protects_the_favourite() {
        // Média 0,45 contra 0,5 com dispersão grande: dentro de 3 erros-padrão.
        let stats = [stat(10, 0.45, 0.4), stat(10, 0.5, 0.4)];
        assert_eq!(choose(&stats, &[0.9, 0.1], 3.0, false, None), 0);
    }

    #[test]
    fn a_saving_defense_needs_twice_the_evidence() {
        // A diferença de 0,1 entre as médias, com dispersão 0,05 e 10 visitas, passa de 3
        // erros-padrão (≈ 0,067) mas não de 6 (≈ 0,134).
        let stats = [stat(10, 0.5, 0.05), stat(10, 0.6, 0.05)];
        let priors = [0.9, 0.1];
        assert_eq!(
            choose(&stats, &priors, 3.0, false, None),
            1,
            "pedido comum: a prova basta"
        );
        // O favorito (0) é uma carta que salva o herói e o "PASS" é a opção 1: pede o dobro.
        assert_eq!(choose(&stats, &priors, 3.0, true, Some(1)), 0);
        // O favorito é o próprio "PASS": a defesa não protege ninguém, vale a regra comum.
        assert_eq!(choose(&stats, &priors, 3.0, true, Some(0)), 1);
    }
}
