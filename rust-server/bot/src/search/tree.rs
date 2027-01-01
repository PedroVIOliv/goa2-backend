//! The search tree, in an arena of the right size.
//!
//! Reference: `search/node.py` (`Node`: `update`, `should_expand`, `expand`, `select`). Every node is
//! a decision of the searching team (a MAX node): it keeps only visits and the sum and the sum of squares of the
//! values. The children are edges in a linked list inside an arena; nothing is allocated per node.
//!
//! **Cap.** Each simulation reveals at most one new child (the expansion ends the descent), so the
//! tree has at most `iterations + 1` nodes and `iterations` edges. `reset` sets the node cap; going past
//! it is `SearchError::TreeFull` (it never happens with `Search::run`'s loop, it is only the safety
//! net). The arena is reused from one decision to the next (`clear` keeps the capacity).

use super::SearchError;
use super::key::Key;
use goa2::py::PyRandom;

/// The index of a node in the arena. Node 0 is the root.
pub(crate) type NodeId = u32;

pub(crate) const ROOT: NodeId = 0;
const NONE: u32 = u32::MAX;

/// A node: Python's `visits`, `total_value` and `total_squared_value`.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Node {
    pub(crate) visits: u32,
    pub(crate) total: f64,
    pub(crate) total_sq: f64,
    head: u32,
    children: u16,
    /// Some visit reached this node by a detour: not as the very next decision of the same hero's
    /// action, but after another hero acted or the turn changed (`Engine::follows`). Only the root's
    /// children are marked, and `lock::line` reads only the ones that are not. (It fits in the node's
    /// padding: the size stays 32 bytes.)
    pub(crate) detour: bool,
}

impl Node {
    const fn new() -> Node {
        Node {
            visits: 0,
            total: 0.0,
            total_sq: 0.0,
            head: NONE,
            children: 0,
            detour: false,
        }
    }

    /// `Node.q`: the mean, 0 with no visit.
    #[inline]
    pub(crate) fn q(&self) -> f64 {
        if self.visits > 0 {
            self.total / f64::from(self.visits)
        } else {
            0.0
        }
    }
}

/// A node's selection rule.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Rule<'a> {
    pub uct_c: f64,
    pub puct_c: f64,
    /// The priors aligned with `legal`; they only count with `puct_c > 0`.
    pub priors: Option<&'a [f64]>,
}

#[derive(Copy, Clone, Debug)]
struct Edge {
    key: Key,
    child: NodeId,
    next: u32,
}

/// The arena of nodes and edges.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    max_nodes: usize,
}

impl Tree {
    /// Empties the tree (keeping the capacity), sets the node cap and creates the root.
    pub(crate) fn reset(&mut self, max_nodes: usize) {
        self.nodes.clear();
        self.edges.clear();
        self.max_nodes = max_nodes.max(1);
        self.nodes.reserve(self.max_nodes);
        self.edges.reserve(self.max_nodes);
        self.nodes.push(Node::new());
    }

    #[inline]
    pub(crate) fn node(&self, id: NodeId) -> &Node {
        &self.nodes[id as usize]
    }

    /// How many nodes the tree has now.
    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The bytes the arena occupies now (the reserved capacity, what actually weighs).
    pub(crate) fn bytes(&self) -> usize {
        self.nodes.capacity() * size_of::<Node>() + self.edges.capacity() * size_of::<Edge>()
    }

    /// The child of `node` that move `key` leads to, if it has already been revealed.
    #[inline]
    pub(crate) fn child(&self, node: NodeId, key: Key) -> Option<NodeId> {
        let mut at = self.nodes[node as usize].head;
        while at != NONE {
            let edge = &self.edges[at as usize];
            if edge.key == key {
                return Some(edge.child);
            }
            at = edge.next;
        }
        None
    }

    /// The revealed children of `node`: the move and the child's id, newest first.
    pub(crate) fn children(&self, node: NodeId) -> impl Iterator<Item = (Key, NodeId)> + '_ {
        let mut at = self.nodes[node as usize].head;
        std::iter::from_fn(move || {
            if at == NONE {
                return None;
            }
            let edge = &self.edges[at as usize];
            at = edge.next;
            Some((edge.key, edge.child))
        })
    }

    /// Notes that a visit reached `node` by a detour (`Node::detour`).
    #[inline]
    pub(crate) fn mark_detour(&mut self, node: NodeId) {
        self.nodes[node as usize].detour = true;
    }

    /// `Node.update`.
    #[inline]
    pub(crate) fn update(&mut self, node: NodeId, value: f64) {
        let n = &mut self.nodes[node as usize];
        n.visits += 1;
        n.total += value;
        n.total_sq += value * value;
    }

    /// `Node.should_expand`: does progressive widening let one more child be revealed now?
    pub(crate) fn should_expand(
        &self,
        node: NodeId,
        legal: &[Key],
        widen_c: f64,
        widen_alpha: f64,
    ) -> bool {
        let expanded = legal
            .iter()
            .filter(|&&k| self.child(node, k).is_some())
            .count();
        if expanded == legal.len() {
            return false;
        }
        let visits = f64::from(self.nodes[node as usize].visits);
        // `max(1, math.ceil(widen_c * (visits ** widen_alpha)))`.
        let limit = (widen_c * visits.powf(widen_alpha)).ceil().max(1.0);
        (expanded as f64) < limit
    }

    /// `Node.expand`: reveals a new child and returns its index in `legal`. With `order` (the
    /// indices of `legal`, from best to worst), the first not yet revealed; without, a draw
    /// among the unrevealed.
    pub(crate) fn expand(
        &mut self,
        node: NodeId,
        legal: &[Key],
        rng: &mut PyRandom,
        order: Option<&[u32]>,
    ) -> Result<(usize, NodeId), SearchError> {
        let pick = match order.and_then(|o| {
            o.iter()
                .map(|&i| i as usize)
                .find(|&i| self.child(node, legal[i]).is_none())
        }) {
            Some(i) => i,
            None => {
                // Without an order (or an order that does not cover all): draws among the unrevealed.
                let open: Vec<usize> = (0..legal.len())
                    .filter(|&i| self.child(node, legal[i]).is_none())
                    .collect();
                let at = rng
                    .choice_index(open.len())
                    .map_err(|_| SearchError::Internal("expansion with nothing left to reveal"))?;
                open[at]
            }
        };
        let child = self.add_child(node, legal[pick])?;
        Ok((pick, child))
    }

    fn add_child(&mut self, node: NodeId, key: Key) -> Result<NodeId, SearchError> {
        if self.nodes.len() >= self.max_nodes {
            return Err(SearchError::TreeFull {
                nodes: self.nodes.len(),
            });
        }
        let child = self.nodes.len() as NodeId;
        self.nodes.push(Node::new());
        let parent = &mut self.nodes[node as usize];
        self.edges.push(Edge {
            key,
            child,
            next: parent.head,
        });
        parent.head = (self.edges.len() - 1) as u32;
        parent.children += 1;
        Ok(child)
    }

    /// `Node.select`: among the already revealed children (in the order of `legal`), the one with the highest score; the
    /// tie goes to a draw (`rng.choice(top)`, which spends words even with a single candidate).
    /// Returns the index in `legal`. With `priors` (aligned with `legal`) and `puct_c > 0` the score is
    /// PUCT's, `Q + c * P * sqrt(N + 1) / (1 + n)`; otherwise UCB1's, with the unvisited child worth
    /// infinity. `top` is a reused workspace.
    pub(crate) fn select(
        &self,
        node: NodeId,
        legal: &[Key],
        rule: Rule<'_>,
        rng: &mut PyRandom,
        top: &mut Vec<usize>,
    ) -> Result<usize, SearchError> {
        let Rule {
            uct_c,
            puct_c,
            priors,
        } = rule;
        let parent = &self.nodes[node as usize];
        top.clear();
        let mut best = f64::NEG_INFINITY;
        let mut consider = |i: usize, score: f64, top: &mut Vec<usize>| {
            if top.is_empty() || score > best {
                best = score;
                top.clear();
                top.push(i);
            } else if score == best {
                top.push(i);
            }
        };
        match priors {
            Some(priors) if puct_c > 0.0 => {
                let sqrt_n = f64::from(parent.visits + 1).sqrt();
                for (i, &key) in legal.iter().enumerate() {
                    if let Some(c) = self.child(node, key) {
                        let child = &self.nodes[c as usize];
                        // `puct_c * p * sqrt_n / (1 + visits)`, from left to right.
                        let score =
                            child.q() + puct_c * priors[i] * sqrt_n / f64::from(1 + child.visits);
                        consider(i, score, top);
                    }
                }
            }
            _ => {
                let log_n = f64::from(parent.visits + 1).ln();
                for (i, &key) in legal.iter().enumerate() {
                    if let Some(c) = self.child(node, key) {
                        let child = &self.nodes[c as usize];
                        let score = if child.visits == 0 {
                            f64::INFINITY
                        } else {
                            child.q() + uct_c * (log_n / f64::from(child.visits)).sqrt()
                        };
                        consider(i, score, top);
                    }
                }
            }
        }
        let at = rng
            .choice_index(top.len())
            .map_err(|_| SearchError::Internal("selection at a node with no revealed child"))?;
        Ok(top[at])
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(n: u16) -> Vec<Key> {
        (0..n).map(Key::Card).collect()
    }

    #[test]
    fn widening_opens_one_child_then_follows_the_root_schedule() {
        let mut tree = Tree::default();
        tree.reset(16);
        let legal = keys(4);
        let mut rng = PyRandom::from_int(1);
        // No visit: the limit is 1 (`max(1, ceil(0))`) and nothing was revealed.
        assert!(tree.should_expand(ROOT, &legal, 1.0, 0.5));
        let (i, child) = tree
            .expand(ROOT, &legal, &mut rng, Some(&[2, 0, 1, 3]))
            .unwrap();
        assert_eq!(i, 2);
        tree.update(ROOT, 0.5);
        tree.update(child, 0.5);
        // One visit: ceil(1 * 1^0.5) = 1, it already has 1 child: does not open.
        assert!(!tree.should_expand(ROOT, &legal, 1.0, 0.5));
        // 2 visits: ceil(sqrt 2) = 2.
        tree.update(ROOT, 0.5);
        assert!(tree.should_expand(ROOT, &legal, 1.0, 0.5));
        // The order follows the best one still closed.
        let (i, _) = tree
            .expand(ROOT, &legal, &mut rng, Some(&[2, 0, 1, 3]))
            .unwrap();
        assert_eq!(i, 0);
    }

    #[test]
    fn puct_prefers_the_prior_when_values_tie_and_consumes_a_draw_for_a_single_candidate() {
        let mut tree = Tree::default();
        tree.reset(8);
        let legal = keys(2);
        let mut rng = PyRandom::from_int(7);
        for i in 0..2 {
            let (_, c) = tree.expand(ROOT, &legal, &mut rng, Some(&[0, 1])).unwrap();
            tree.update(c, 0.5);
            tree.update(ROOT, 0.5);
            let _ = i;
        }
        let before = rng.words_drawn();
        let mut top = Vec::new();
        let pick = tree
            .select(
                ROOT,
                &legal,
                Rule {
                    uct_c: 1.4,
                    puct_c: 1.5,
                    priors: Some(&[0.9, 0.1]),
                },
                &mut rng,
                &mut top,
            )
            .unwrap();
        assert_eq!(pick, 0);
        assert_eq!(top, [0]);
        assert!(
            rng.words_drawn() > before,
            "choice spends a word with a single candidate"
        );
    }

    #[test]
    fn ucb1_visits_an_unvisited_child_first() {
        let mut tree = Tree::default();
        tree.reset(8);
        let legal = keys(2);
        let mut rng = PyRandom::from_int(3);
        let (_, a) = tree.expand(ROOT, &legal, &mut rng, Some(&[0, 1])).unwrap();
        let (_, _b) = tree.expand(ROOT, &legal, &mut rng, Some(&[0, 1])).unwrap();
        tree.update(a, 1.0);
        tree.update(ROOT, 1.0);
        let mut top = Vec::new();
        let pick = tree
            .select(
                ROOT,
                &legal,
                Rule {
                    uct_c: 1.4,
                    puct_c: 0.0,
                    priors: None,
                },
                &mut rng,
                &mut top,
            )
            .unwrap();
        assert_eq!(pick, 1, "the unvisited child is worth infinity");
    }

    /// The detour flag lives in the node's padding: the arena (`iterations + 1` nodes) weighs what it did.
    #[test]
    fn a_node_stays_at_32_bytes() {
        assert_eq!(size_of::<Node>(), 32);
    }

    #[test]
    fn a_detour_is_marked_for_good() {
        let mut tree = Tree::default();
        tree.reset(4);
        let legal = keys(2);
        let mut rng = PyRandom::from_int(2);
        let (_, child) = tree.expand(ROOT, &legal, &mut rng, Some(&[0, 1])).unwrap();
        assert!(!tree.node(child).detour);
        tree.mark_detour(child);
        tree.update(child, 0.5);
        assert!(tree.node(child).detour);
    }

    #[test]
    fn the_arena_never_passes_its_ceiling() {
        let mut tree = Tree::default();
        tree.reset(2);
        let legal = keys(3);
        let mut rng = PyRandom::from_int(5);
        tree.expand(ROOT, &legal, &mut rng, Some(&[0, 1, 2]))
            .unwrap();
        let err = tree
            .expand(ROOT, &legal, &mut rng, Some(&[0, 1, 2]))
            .unwrap_err();
        assert!(matches!(err, SearchError::TreeFull { nodes: 2 }));
    }
}
