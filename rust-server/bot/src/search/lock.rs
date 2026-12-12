//! The lock: the move the search plays from the root's statistics.
//!
//! Reference: `ismcts/engine.py` (`choose_root_action`, `_prior_favourites`, `_normalize_weights`).
//! With no prior (or no `evidence_z`) it is the most robust child: most visits, then highest mean, then
//! the caller's order. With both, the rule of thumb's suggestion stays, unless the child with the
//! highest mean beats it by more than `z` standard errors of the two means, with the two options explored
//! at least `MIN_VISITS` times; then the options that the best clearly beats drop out and the prior chooses
//! among those that are left.
//!
//! Everything here works over indices of `legal` (the caller's order), never over the keys.

use goa2::py::float_sum;

/// The smallest number of visits for an option's mean to count as evidence
/// (`_EVIDENCE_MIN_VISITS`).
pub const MIN_VISITS: u32 = 8;
/// The smallest difference in value (in [0, 1]) that the lock treats as evidence (`_EVIDENCE_FLOOR`).
const EVIDENCE_FLOOR: f64 = 0.02;
/// Letting the hero die when the favorite is a defense that saves them asks for double the evidence
/// (`_SAVING_DEFENSE_Z`, `_SAVING_DEFENSE_FLOOR`).
const SAVING_DEFENSE_Z: f64 = 2.0;
const SAVING_DEFENSE_FLOOR: f64 = 0.05;

/// What the root knows about an option: its child.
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

/// `rank`: the child's `(visits, mean)`, `(0, 0.0)` with no child. Compares like Python's tuple.
fn better(a: (u32, f64), b: (u32, f64)) -> bool {
    a.0 > b.0 || (a.0 == b.0 && a.1 > b.1)
}

fn rank(stats: &[Option<Stat>], i: usize) -> (u32, f64) {
    stats[i].map_or((0, 0.0), |s| (s.visits, s.q()))
}

/// The first element of `from` with the highest `rank` (Python's `max` keeps the first tie).
fn max_by_rank(stats: &[Option<Stat>], from: impl IntoIterator<Item = usize>) -> Option<usize> {
    let mut best: Option<usize> = None;
    for i in from {
        if best.is_none_or(|b| better(rank(stats, i), rank(stats, b))) {
            best = Some(i);
        }
    }
    best
}

/// The most robust child: `max(legal, key=rank)`. With empty `legal`, `None`.
pub fn robust(stats: &[Option<Stat>]) -> Option<usize> {
    max_by_rank(stats, 0..stats.len())
}

/// `_prior_favourites`: the options that the prior scores highest (several when it has no
/// preference), in the order of `legal`.
pub fn favourites(priors: &[f64]) -> Vec<usize> {
    let top = priors.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    (0..priors.len())
        .filter(|&i| priors[i] >= top - 1e-9)
        .collect()
}

/// Whether option `i` is one of `favourites(priors)`, without building the list.
pub fn is_favourite(priors: &[f64], i: usize) -> bool {
    let top = priors.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    priors.get(i).is_some_and(|&p| p >= top - 1e-9)
}

/// `_normalize_weights`: the softmax of the scores, shifted by the largest, in the order of `legal`. `None`
/// with no scores or with a sum that does not exceed zero. `out` is cleared first.
pub fn softmax(weights: &[f64], out: &mut Vec<f64>) -> bool {
    out.clear();
    if weights.is_empty() {
        return false;
    }
    let hi = weights.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    out.extend(weights.iter().map(|w| (w - hi).exp()));
    // Python's `sum` (3.12 onward) is compensated, not the left-to-right sum.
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

/// `choose_root_action` with prior and `evidence_z`: the index of the move played. `pass` is the index of the
/// "PASS" option, if the request has one; `defense` says the request is a defense.
pub fn choose(
    stats: &[Option<Stat>],
    priors: &[f64],
    evidence_z: f64,
    defense: bool,
    pass: Option<usize>,
) -> usize {
    let robust_pick = robust(stats).unwrap_or(0);
    // Among the options that the prior scores equal it has no preference (the first of the list
    // would favor the hand's order): the search chooses.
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
    // `max(explored, key=q)`: the first with the highest mean.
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
        // Simulations that all end equal measure no noise at all; a tiny difference
        // between two of them is not evidence either.
        best.q() - child.q() > f64::max(z * noise, floor)
    };
    let saves_the_hero = defense && pass != Some(suggested);
    if saves_the_hero {
        // The favorite saves the hero (a pass would be the favorite if no card saved): dying
        // asks for the strongest proof.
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
    // The favorite falling does not prove that the best beats the prior's second option: whatever the best
    // does not clearly beat stays, and the prior chooses among them (then the `rank`).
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
        // Values at `mean ± spread` half and half: variance `spread²`.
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
        assert_eq!(robust(&equal), Some(0), "total tie: the caller's order");
        assert_eq!(robust(&[]), None);
    }

    #[test]
    fn favourites_are_all_the_equally_rated_ones() {
        assert_eq!(favourites(&[0.5, 0.5]), [0, 1]);
        assert_eq!(favourites(&[0.2, 0.7, 0.1]), [1]);
        assert_eq!(favourites(&[0.5, 0.5 - 5e-10]), [0, 1], "within 1e-9");
        for priors in [[0.5, 0.5].as_slice(), &[0.2, 0.7, 0.1], &[0.5, 0.5 - 5e-10]] {
            let listed = favourites(priors);
            for i in 0..priors.len() + 1 {
                assert_eq!(is_favourite(priors, i), listed.contains(&i));
            }
        }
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
        // The favorite (0) has 7 visits: the lock does not even look at the rest.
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
        // 0 (favorite) is worth 0.2; 1 is worth 0.8; 2 is worth 0.79: the 0.01 difference is below the
        // 0.02 floor, so 2 survives, and the prior prefers it to 1.
        let stats = [stat(10, 0.2, 0.0), stat(10, 0.8, 0.0), stat(10, 0.79, 0.0)];
        let pick = choose(&stats, &[0.6, 0.1, 0.3], 3.0, false, None);
        assert_eq!(
            pick, 2,
            "the prior prefers 2 among those the best does not beat"
        );
        // Without 2 explored, only 1 is left.
        let stats = [stat(10, 0.2, 0.0), stat(10, 0.8, 0.0), None];
        assert_eq!(choose(&stats, &[0.6, 0.1, 0.3], 3.0, false, None), 1);
    }

    #[test]
    fn noise_protects_the_favourite() {
        // Mean 0.45 against 0.5 with a large spread: within 3 standard errors.
        let stats = [stat(10, 0.45, 0.4), stat(10, 0.5, 0.4)];
        assert_eq!(choose(&stats, &[0.9, 0.1], 3.0, false, None), 0);
    }

    #[test]
    fn a_saving_defense_needs_twice_the_evidence() {
        // The 0.1 difference between the means, with spread 0.05 and 10 visits, exceeds 3
        // standard errors (≈ 0.067) but not 6 (≈ 0.134).
        let stats = [stat(10, 0.5, 0.05), stat(10, 0.6, 0.05)];
        let priors = [0.9, 0.1];
        assert_eq!(
            choose(&stats, &priors, 3.0, false, None),
            1,
            "ordinary request: the proof is enough"
        );
        // The favorite (0) is a card that saves the hero and the "PASS" is option 1: asks for double.
        assert_eq!(choose(&stats, &priors, 3.0, true, Some(1)), 0);
        // The favorite is the "PASS" itself: the defense protects nobody, the ordinary rule holds.
        assert_eq!(choose(&stats, &priors, 3.0, true, Some(0)), 1);
    }
}
