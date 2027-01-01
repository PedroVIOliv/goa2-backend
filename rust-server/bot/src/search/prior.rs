//! The root's prior from the network's policy head (`SearchConfig::net_prior`).
//!
//! The rule of thumb's prior (a softmax of its scores over the legal moves) can be mixed with the
//! policy head's: `p = (1 - w) * rule + w * network`, both as distributions over the root's legal
//! moves. The network scores the translator's **candidates** (`tensor::decision`), in the translator's
//! order, which is not the search's list of moves: this file maps one to the other.
//!
//! - **planning**: the cards of the hand, then the "I'm done" in the second card's window: the search's
//!   own `hand_keys`;
//! - **a request**: its options without the listed "SKIP" when the request can skip, then the "SKIP"
//!   (the translator's `input`).
//!
//! The search's list collapses repeated options (`request_keys`) and the candidates do not: a move
//! takes the logit of the first candidate with its key, the same one that the generator's policy row
//! (`writer.rs`) gives the visits to.

use super::key::Key;
use goa2::engine::{Choice, Request, Sel};
use goa2::py::float_sum;

/// The keys of the candidates the translator builds for `request`, in its order (`out` is cleared first).
pub(crate) fn request_candidates(request: &Request, out: &mut Vec<Key>) {
    out.clear();
    out.extend(
        request
            .options
            .iter()
            .filter(|s| !(request.can_skip && matches!(s, Sel::Choice(Choice::Skip))))
            .map(|&s| Key::of(s)),
    );
    if request.can_skip {
        out.push(Key::Skip);
    }
}

/// The network's distribution over `legal`: the softmax of the logits of the candidates that match a legal
/// move, in the order of `legal`. A move with no candidate gets 0 (it keeps only the rule's part of the
/// mix). `false`, with `out` empty, when no legal move has a candidate.
///
/// `candidates[i]` is the key of the candidate that `logits[i]` scores; the two have the same length.
pub(crate) fn distribution(
    candidates: &[Key],
    logits: &[f32],
    legal: &[Key],
    out: &mut Vec<f64>,
) -> bool {
    out.clear();
    let mut top = f64::NEG_INFINITY;
    for key in legal {
        let logit = candidates
            .iter()
            .position(|c| c == key)
            .and_then(|i| logits.get(i))
            .map_or(f64::NEG_INFINITY, |&l| f64::from(l));
        top = top.max(logit);
        out.push(logit);
    }
    if !top.is_finite() {
        out.clear();
        return false;
    }
    // Shifted by the largest, as the rule's softmax is; `exp(-inf)` is the 0 of a move with no candidate.
    for v in out.iter_mut() {
        *v = (*v - top).exp();
    }
    let total = float_sum(out.iter().copied());
    for v in out.iter_mut() {
        *v /= total;
    }
    true
}

/// `rule` becomes `(1 - weight) * rule + weight * network`, move by move (the two have the same length and
/// sum to one, and so does the result). With `weight` 0 it is `rule` to the bit, with 1 it is `network`.
pub(crate) fn mix(rule: &mut [f64], network: &[f64], weight: f64) {
    for (r, n) in rule.iter_mut().zip(network) {
        *r = (1.0 - weight) * *r + weight * n;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goa2::engine::{Player, ReqKind};

    fn request(options: Vec<Sel>, can_skip: bool) -> Request {
        let mut r = Request::new(ReqKind::SelectNumber, Player::Hero(0), "x", options);
        r.can_skip = can_skip;
        r
    }

    fn sum(p: &[f64]) -> f64 {
        p.iter().sum()
    }

    #[test]
    fn the_candidates_of_a_request_end_with_the_skip_and_drop_the_listed_one() {
        let mut keys = Vec::new();
        let n = |i| Key::Sel(Sel::Int(i));
        request_candidates(&request(vec![Sel::Int(1), Sel::Int(2)], false), &mut keys);
        assert_eq!(keys, [n(1), n(2)]);
        request_candidates(&request(vec![Sel::Int(1), Sel::Int(2)], true), &mut keys);
        assert_eq!(keys, [n(1), n(2), Key::Skip]);
        // The "SKIP" the request lists is the closing one, not a second candidate.
        let listed = vec![Sel::Int(1), Sel::Choice(Choice::Skip), Sel::Int(2)];
        request_candidates(&request(listed.clone(), true), &mut keys);
        assert_eq!(keys, [n(1), n(2), Key::Skip]);
        // A request that cannot skip keeps the "SKIP" option where it is, as a candidate of its own.
        request_candidates(&request(listed, false), &mut keys);
        assert_eq!(keys, [n(1), Key::Skip, n(2)]);
        // A repeated option is two candidates (the search's list has one key).
        request_candidates(&request(vec![Sel::Int(2), Sel::Int(2)], false), &mut keys);
        assert_eq!(keys, [n(2), n(2)]);
    }

    #[test]
    fn the_distribution_follows_the_legal_order_and_sums_to_one() {
        // Candidates in the translator's order, the moves in the search's: the logits move with their key.
        let cands = [Key::Card(7), Key::Card(3), Key::Finish];
        let logits = [0.0f32, 1.0, -1.0];
        let legal = [Key::Finish, Key::Card(7), Key::Card(3)];
        let mut p = Vec::new();
        assert!(distribution(&cands, &logits, &legal, &mut p));
        assert!((sum(&p) - 1.0).abs() < 1e-12);
        let e = [(-1.0f64).exp(), 0.0f64.exp(), 1.0f64.exp()];
        let total: f64 = e.iter().sum();
        for (got, want) in p.iter().zip(e) {
            assert!(
                (got - want / total).abs() < 1e-12,
                "{got} against {}",
                want / total
            );
        }
    }

    #[test]
    fn a_move_without_a_candidate_gets_nothing_and_the_rest_still_sums_to_one() {
        let cands = [Key::Card(1), Key::Card(2)];
        let logits = [2.0f32, 2.0];
        // Card 9 is legal and nobody scored it; card 2 is scored and not legal.
        let legal = [Key::Card(1), Key::Card(9)];
        let mut p = Vec::new();
        assert!(distribution(&cands, &logits, &legal, &mut p));
        assert_eq!(p, [1.0, 0.0]);
        // Nothing legal has a candidate: no distribution at all.
        assert!(!distribution(&cands, &logits, &[Key::Card(9)], &mut p));
        assert!(p.is_empty());
        assert!(!distribution(&cands, &logits, &[], &mut p));
    }

    #[test]
    fn a_repeated_candidate_takes_the_first_ones_logit() {
        let cands = [Key::Card(1), Key::Card(1), Key::Card(2)];
        let logits = [0.0f32, 50.0, 0.0];
        let mut p = Vec::new();
        assert!(distribution(
            &cands,
            &logits,
            &[Key::Card(1), Key::Card(2)],
            &mut p
        ));
        assert_eq!(p, [0.5, 0.5]);
    }

    #[test]
    fn huge_negative_logits_do_not_underflow_the_shift() {
        // The move head's scores go down to about -99: the shift by the largest keeps them finite.
        let cands = [Key::Card(1), Key::Card(2)];
        let mut p = Vec::new();
        assert!(distribution(
            &cands,
            &[-99.0, -99.0],
            &[Key::Card(1), Key::Card(2)],
            &mut p
        ));
        assert_eq!(p, [0.5, 0.5]);
        assert!(distribution(
            &cands,
            &[-99.0, 0.0],
            &[Key::Card(1), Key::Card(2)],
            &mut p
        ));
        assert!(p[0] < 1e-40 && (p[1] - 1.0).abs() < 1e-12);
    }

    #[test]
    fn the_mix_is_the_rule_at_zero_the_network_at_one_and_always_sums_to_one() {
        let rule = [0.7, 0.2, 0.1];
        let net = [0.1, 0.1, 0.8];
        let mut p = rule;
        mix(&mut p, &net, 0.0);
        assert_eq!(p, rule, "weight 0 is the rule, to the bit");
        let mut p = rule;
        mix(&mut p, &net, 1.0);
        assert_eq!(p, net, "weight 1 is the network, to the bit");
        for w in [0.1, 0.25, 0.5, 0.9] {
            let mut p = rule;
            mix(&mut p, &net, w);
            assert!((sum(&p) - 1.0).abs() < 1e-12, "{w}");
            for i in 0..3 {
                assert!((p[i] - ((1.0 - w) * rule[i] + w * net[i])).abs() < 1e-15);
            }
        }
    }
}
