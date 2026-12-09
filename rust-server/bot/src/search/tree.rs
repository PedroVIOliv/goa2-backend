//! A árvore da busca, numa arena de tamanho certo.
//!
//! Referência: `search/node.py` (`Node`: `update`, `should_expand`, `expand`, `select`). Todo nó é
//! uma decisão do time que busca (um nó MAX): guarda só visitas e a soma e a soma dos quadrados dos
//! valores. Os filhos são arestas numa lista encadeada dentro de uma arena; nada é alocado por nó.
//!
//! **Teto.** Cada simulação revela no máximo um filho novo (a expansão encerra a descida), então a
//! árvore tem no máximo `iterações + 1` nós e `iterações` arestas. `reset` fixa o teto de nós; passar
//! dele é `SearchError::TreeFull` (nunca acontece com o laço de `Search::run`, é só a rede de
//! segurança). A arena é reaproveitada de uma decisão para a outra (`clear` guarda a capacidade).

use super::SearchError;
use super::key::Key;
use goa2::py::PyRandom;

/// O índice de um nó na arena. O nó 0 é a raiz.
pub(crate) type NodeId = u32;

pub(crate) const ROOT: NodeId = 0;
const NONE: u32 = u32::MAX;

/// Um nó: `visits`, `total_value` e `total_squared_value` do Python.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Node {
    pub(crate) visits: u32,
    pub(crate) total: f64,
    pub(crate) total_sq: f64,
    head: u32,
    children: u16,
}

impl Node {
    const fn new() -> Node {
        Node {
            visits: 0,
            total: 0.0,
            total_sq: 0.0,
            head: NONE,
            children: 0,
        }
    }

    /// `Node.q`: a média, 0 sem visita.
    #[inline]
    pub(crate) fn q(&self) -> f64 {
        if self.visits > 0 {
            self.total / f64::from(self.visits)
        } else {
            0.0
        }
    }
}

/// A regra de seleção de um nó.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Rule<'a> {
    pub uct_c: f64,
    pub puct_c: f64,
    /// Os priors alinhados a `legal`; só valem com `puct_c > 0`.
    pub priors: Option<&'a [f64]>,
}

#[derive(Copy, Clone, Debug)]
struct Edge {
    key: Key,
    child: NodeId,
    next: u32,
}

/// A arena de nós e arestas.
#[derive(Debug, Default)]
pub(crate) struct Tree {
    nodes: Vec<Node>,
    edges: Vec<Edge>,
    max_nodes: usize,
}

impl Tree {
    /// Esvazia a árvore (guardando a capacidade), fixa o teto de nós e cria a raiz.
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

    /// Quantos nós a árvore tem agora.
    pub(crate) fn len(&self) -> usize {
        self.nodes.len()
    }

    /// Os bytes que a arena ocupa agora (a capacidade reservada, o que de fato pesa).
    pub(crate) fn bytes(&self) -> usize {
        self.nodes.capacity() * size_of::<Node>() + self.edges.capacity() * size_of::<Edge>()
    }

    /// O filho de `node` que o lance `key` leva, se já foi revelado.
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

    /// `Node.update`.
    #[inline]
    pub(crate) fn update(&mut self, node: NodeId, value: f64) {
        let n = &mut self.nodes[node as usize];
        n.visits += 1;
        n.total += value;
        n.total_sq += value * value;
    }

    /// `Node.should_expand`: a abertura progressiva deixa revelar mais um filho agora?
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

    /// `Node.expand`: revela um filho novo e devolve o índice dele em `legal`. Com `order` (os
    /// índices de `legal`, do melhor para o pior), o primeiro ainda não revelado; sem, um sorteio
    /// entre os não revelados.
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
                // Sem ordem (ou uma ordem que não cobre todos): sorteia entre os não revelados.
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

    /// `Node.select`: entre os filhos já revelados (na ordem de `legal`), o de maior pontuação; o
    /// empate vai a sorteio (`rng.choice(top)`, que gasta palavras mesmo com um candidato só).
    /// Devolve o índice em `legal`. Com `priors` (alinhados a `legal`) e `puct_c > 0` a pontuação é a
    /// do PUCT, `Q + c * P * sqrt(N + 1) / (1 + n)`; senão a do UCB1, com o filho sem visita valendo
    /// infinito. `top` é um espaço de trabalho reaproveitado.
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
                        // `puct_c * p * sqrt_n / (1 + visits)`, da esquerda para a direita.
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
        // Sem visita: o limite é 1 (`max(1, ceil(0))`) e nada foi revelado.
        assert!(tree.should_expand(ROOT, &legal, 1.0, 0.5));
        let (i, child) = tree
            .expand(ROOT, &legal, &mut rng, Some(&[2, 0, 1, 3]))
            .unwrap();
        assert_eq!(i, 2);
        tree.update(ROOT, 0.5);
        tree.update(child, 0.5);
        // Uma visita: ceil(1 * 1^0.5) = 1, já tem 1 filho: não abre.
        assert!(!tree.should_expand(ROOT, &legal, 1.0, 0.5));
        // 2 visitas: ceil(sqrt 2) = 2.
        tree.update(ROOT, 0.5);
        assert!(tree.should_expand(ROOT, &legal, 1.0, 0.5));
        // A ordem segue o melhor ainda fechado.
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
            "choice gasta palavra com um só candidato"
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
        assert_eq!(pick, 1, "o filho sem visita vale infinito");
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
