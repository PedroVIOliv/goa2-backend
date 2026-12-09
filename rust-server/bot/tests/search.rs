//! B8 do bot: a busca conferida contra o Python.
//!
//! **Prova 1** (as 5 partidas da busca com a nota de material, gravadas no B0 com 9, 16 e 32
//! simulações): o condutor refaz cada partida com a fita (as respostas do Python aplicadas) e, em
//! cada decisão de busca, o Rust busca também, sobre o mesmo estado, com a regra de bolso do time
//! semeada como a do Python e o gerador da busca nascido da mesma semente de 256 bits. Confere-se,
//! decisão a decisão:
//!
//! - o prior de cada opção da raiz (os 64 bits do f64);
//! - em cada simulação: as palavras que o gerador da busca gastou (antes e depois), as que a regra
//!   de bolso do time gastou, a opção da raiz que levou a visita, a profundidade, a nota de cada
//!   folha pedida e o valor devolvido à raiz (os 64 bits);
//! - por opção da raiz: visitas, soma e soma dos quadrados dos valores, e as mesmas da raiz;
//! - o filho mais robusto, o lance depois da trava e se a busca nem simulou (um lance só, ou o
//!   favorito sozinho com menos de 16 simulações).
//!
//! A mensagem de falha nomeia a partida, a decisão, a simulação e a opção. Nada leva um gerador à
//! posição gravada: uma divergência aparece onde nasce e a partida segue com a resposta do Python.
//! O Linux confere os bits; em outro sistema a conta pode diferir no último bit (`exp`, `tanh`,
//! `ln` são da libm de cada um) e o teste só relata.

mod support;

use goa2::domain::state::{Game, State};
use goa2_bot::net::Net;
use goa2_bot::search::{
    Control, HybridLeaf, Key, Leaf, LeafAt, Material, NetValue, Query, Reach, Root, RootKind,
    Search, SearchConfig, SearchError, SimTrace, Skipped, StableValue, Thumbs, Watch, hand_keys,
    request_keys,
};
use goa2_bot::tape::Tape;
use goa2_bot::tensor::boundary::Boundary;
use goa2_bot::tensor::decision::Translator;
use goa2_bot::tensor::schema::Schemas;
use goa2_bot::{Agent, Answer, Ask, Config, Limits, Memos, MoveLog, Plan, Thumb, play};
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::Duration;
use support::{fixtures, heroes, lines, recorded, start};

/// O inteiro decimal de uma semente (até 256 bits) em bytes, o mais significativo primeiro.
fn decimal_to_be(text: &str) -> Vec<u8> {
    let mut bytes: Vec<u8> = vec![0];
    for digit in text.bytes() {
        assert!(digit.is_ascii_digit(), "semente {text:?}");
        let mut carry = u32::from(digit - b'0');
        for b in bytes.iter_mut().rev() {
            let v = u32::from(*b) * 10 + carry;
            *b = (v & 0xff) as u8;
            carry = v >> 8;
        }
        while carry > 0 {
            bytes.insert(0, (carry & 0xff) as u8);
            carry >>= 8;
        }
    }
    bytes
}

fn bits(hex: &Value) -> Option<f64> {
    hex.as_str()
        .and_then(|h| u64::from_str_radix(h, 16).ok())
        .map(f64::from_bits)
}

fn hex(x: f64) -> String {
    format!("{:016x}", x.to_bits())
}

/// No Linux a conta é a mesma bit a bit (a libm do Python é a do Rust); em outro sistema o último
/// bit pode diferir.
fn same(mine: f64, theirs: f64) -> bool {
    if cfg!(target_os = "linux") {
        mine.to_bits() == theirs.to_bits()
    } else {
        (mine - theirs).abs() <= 1e-9 * theirs.abs().max(1e-300)
    }
}

/// De onde a folha hybrid tira a nota da rede: a gravada pelo Python (prova 2, a rede fora da
/// conta) ou a rede de verdade (prova 3).
enum Source {
    Feed(Option<f64>),
    Net(Box<NetValue>),
}

impl StableValue for Source {
    fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
    ) -> Result<f64, SearchError> {
        match self {
            Source::Feed(next) => next
                .take()
                .ok_or(SearchError::Leaf("no recorded note for this leaf")),
            Source::Net(net) => net.value(game, st, boundary, viewer),
        }
    }
}

/// O que a folha de um time viu numa folha da busca.
struct LeafSeen {
    /// A nota que o Python gravou e a que a folha deu.
    note: f64,
    mine: f64,
    /// As palavras da regra de bolso da folha, antes e depois, no Rust e no Python.
    words: (u64, u64),
    theirs: (u64, u64),
    reach: Reach,
}

/// A folha hybrid de um time com as notas gravadas da decisão ao lado: dá a nota e guarda o que
/// a conferência precisa (o gerador da regra de bolso da folha, folha a folha).
struct Judge {
    leaf: HybridLeaf<Source>,
    notes: VecDeque<(f64, u64, u64)>,
    seen: Vec<LeafSeen>,
}

impl Judge {
    fn new(thumb: Thumb, source: Source) -> Judge {
        Judge {
            leaf: HybridLeaf::new(thumb, source),
            notes: VecDeque::new(),
            seen: Vec::new(),
        }
    }

    /// As folhas gravadas da decisão, na ordem em que as simulações as pedem.
    fn load(&mut self, rec: &Value) {
        self.notes.clear();
        self.seen.clear();
        for sim in rec["sims"].as_array().into_iter().flatten() {
            for l in sim["leaves"].as_array().into_iter().flatten() {
                self.notes.push_back((
                    bits(&l[0]).unwrap_or(f64::NAN),
                    l[1].as_u64().unwrap_or(u64::MAX),
                    l[2].as_u64().unwrap_or(u64::MAX),
                ));
            }
        }
    }
}

impl Leaf for Judge {
    fn value(&mut self, at: &LeafAt<'_>) -> Result<f64, SearchError> {
        let (note, w0, w1) = self
            .notes
            .pop_front()
            .ok_or(SearchError::Leaf("a leaf the Python never asked for"))?;
        if let Source::Feed(next) = self.leaf.value_source_mut() {
            *next = Some(note);
        }
        let before = self.leaf.words_drawn();
        let out = self.leaf.value(at);
        if let Source::Feed(next) = self.leaf.value_source_mut() {
            *next = None;
        }
        let mine = out?;
        self.seen.push(LeafSeen {
            note,
            mine,
            words: (before, self.leaf.words_drawn()),
            theirs: (w0, w1),
            reach: self.leaf.last().map_or(Reach::Already, |(r, _)| r),
        });
        Ok(mine)
    }
}

/// O erro que a conferência tolera na nota da rede (`|a - b| / max(1, |b|)`, o de `rede.json`).
const NET_TOLERANCE: f64 = 1e-5;

fn close(mine: f64, theirs: f64) -> bool {
    (mine - theirs).abs() / theirs.abs().max(1.0) <= NET_TOLERANCE
}

/// O que cada simulação deixou, na ordem.
#[derive(Default)]
struct Collector {
    sims: Vec<Sim>,
}

struct Sim {
    words: (u64, u64),
    agent: (u64, u64),
    child: Option<usize>,
    value: f64,
    depth: usize,
    leaves: Vec<f64>,
}

impl Watch for Collector {
    fn simulated(&mut self, t: &SimTrace<'_>) {
        self.sims.push(Sim {
            words: t.words,
            agent: t.agent_words,
            child: t.child,
            value: t.value,
            depth: t.depth,
            leaves: t.leaves.to_vec(),
        });
    }
}

/// O que o teste conta e o que diverge.
#[derive(Default)]
struct Report {
    decisions: u32,
    simulated: u32,
    skipped_singleton: u32,
    skipped_settled: u32,
    sims: u32,
    sim_fields: u32,
    sim_fields_equal: u32,
    options: u32,
    options_equal: u32,
    priors: u32,
    priors_equal: u32,
    chosen: u32,
    chosen_equal: u32,
    /// As raízes em que a trava trocou o lance do filho mais robusto.
    lock_changed: u32,
    spent: std::time::Duration,
    diverged: Vec<String>,
    /// Com a rede de verdade (prova 3) os bits da nota diferem do Python por natureza: o que
    /// diverge vai para `soft`, para ser lido, e só as folhas e os lances são julgados.
    soft_mode: bool,
    soft: Vec<String>,
    /// As folhas pedidas e o que a folha hybrid fez com cada uma.
    leaves: u32,
    leaves_words_equal: u32,
    leaves_already: u32,
    leaves_played: u32,
    leaves_over: u32,
    /// Prova 3: as folhas cuja nota da rede ficou dentro da tolerância da gravada e a maior diferença.
    leaves_close: u32,
    leaves_compared: u32,
    leaf_worst: f64,
    /// Prova 3: decisões em que todas as simulações seguiram o caminho do Python, e as outras.
    decisions_same_path: u32,
    decisions_other_path: u32,
    /// Prova 3: uma linha por decisão em que o lance saiu diferente do Python.
    moved: Vec<String>,
    /// Dessas, as que o empate explica (a diferença das médias cabe na tolerância da rede).
    moved_by_tie: u32,
}

impl Report {
    fn diverge(&mut self, what: String) {
        let list = if self.soft_mode {
            &mut self.soft
        } else {
            &mut self.diverged
        };
        if list.len() < 400 {
            list.push(what);
        }
    }

    fn merge(&mut self, other: Report) {
        self.decisions += other.decisions;
        self.simulated += other.simulated;
        self.skipped_singleton += other.skipped_singleton;
        self.skipped_settled += other.skipped_settled;
        self.sims += other.sims;
        self.sim_fields += other.sim_fields;
        self.sim_fields_equal += other.sim_fields_equal;
        self.options += other.options;
        self.options_equal += other.options_equal;
        self.priors += other.priors;
        self.priors_equal += other.priors_equal;
        self.chosen += other.chosen;
        self.chosen_equal += other.chosen_equal;
        self.lock_changed += other.lock_changed;
        self.spent += other.spent;
        self.diverged.extend(other.diverged);
        self.soft.extend(other.soft);
        self.leaves += other.leaves;
        self.leaves_words_equal += other.leaves_words_equal;
        self.leaves_already += other.leaves_already;
        self.leaves_played += other.leaves_played;
        self.leaves_over += other.leaves_over;
        self.leaves_close += other.leaves_close;
        self.leaves_compared += other.leaves_compared;
        self.leaf_worst = self.leaf_worst.max(other.leaf_worst);
        self.decisions_same_path += other.decisions_same_path;
        self.decisions_other_path += other.decisions_other_path;
        self.moved.extend(other.moved);
        self.moved_by_tie += other.moved_by_tie;
    }
}

struct Replay<'a> {
    tape: Tape,
    decisions: &'a [Value],
    name: &'a str,
    /// Por time (índice de `Team`): a semente da busca e a regra de bolso.
    seeds: [Vec<u8>; 2],
    thumbs: [Thumb; 2],
    search: Search,
    cfg: SearchConfig,
    /// Provas 2 e 3: a folha é a hybrid (a regra de bolso da folha de cada time e a nota da rede,
    /// a gravada ou a de verdade), não a de material.
    judges: Option<[Judge; 2]>,
    /// Guarda os erros da busca em vez de contá-los como divergência (o teste do laço).
    errors: Option<Vec<SearchError>>,
    report: Report,
}

impl Replay<'_> {
    fn search_decision(
        &mut self,
        game: &Game,
        st: &State,
        rec: &Value,
        root: Root<'_>,
        legal: &[Key],
    ) {
        let n = rec["n"].as_u64().unwrap_or(0);
        let name = self.name.to_string();
        let team = game.heroes[root.owner as usize].team.index();
        // O agente do Python de regra de bolso do time: o índice 0 (vermelho) ou 3 (azul).
        let agent_index = (team * 3) as u64;
        let mut collector = Collector::default();
        let before = self.thumbs[team].words_drawn(root.owner);
        let started = std::time::Instant::now();
        let query = Query {
            game,
            st,
            root,
            legal,
            cfg: &self.cfg,
            seed: &self.seeds[team],
        };
        let outcome = match self.judges.as_mut() {
            Some(judges) => {
                let judge = &mut judges[team];
                judge.load(rec);
                let out = self
                    .search
                    .run(&query, &mut self.thumbs[team], judge, &mut collector);
                if out.is_ok() && !judge.notes.is_empty() {
                    self.report.diverge(format!(
                        "{name} decisão {n}: sobraram {} notas de folha gravadas",
                        judge.notes.len()
                    ));
                }
                out
            }
            None => self.search.run(
                &query,
                &mut self.thumbs[team],
                &mut Material,
                &mut collector,
            ),
        };
        self.report.spent += started.elapsed();
        let after = self.thumbs[team].words_drawn(root.owner);
        let r = &mut self.report;
        r.decisions += 1;
        let outcome = match outcome {
            Ok(o) => o,
            Err(e) => {
                match self.errors.as_mut() {
                    Some(errors) => errors.push(e),
                    None => r.diverge(format!("{name} decisão {n}: a busca falhou: {e}")),
                }
                return;
            }
        };
        let theirs_legal = rec["legal"].as_array().map_or(0, Vec::len);
        if theirs_legal != legal.len() {
            r.diverge(format!(
                "{name} decisão {n}: {} opções no Rust, {theirs_legal} no Python",
                legal.len()
            ));
            return;
        }
        let option_name = |j: usize| format!("{} ({})", j, rec["legal"][j]);

        // Se a busca nem simulou.
        let skipped = match outcome.skipped {
            Some(Skipped::Singleton) => Some("singleton"),
            Some(Skipped::Settled) => Some("settled"),
            None => None,
        };
        if skipped != rec["skipped"].as_str() {
            r.diverge(format!(
                "{name} decisão {n}: pulou? Rust {skipped:?}, Python {}",
                rec["skipped"]
            ));
            return;
        }
        match skipped {
            Some("singleton") => r.skipped_singleton += 1,
            Some(_) => r.skipped_settled += 1,
            None => r.simulated += 1,
        }

        // Os priors de cada opção.
        let priors = self.search.priors();
        for (j, theirs) in rec["priors"].as_array().expect("priors").iter().enumerate() {
            let mine = priors.get(j).copied();
            r.priors += 1;
            match (mine, bits(theirs)) {
                (Some(m), Some(t)) if same(m, t) => r.priors_equal += 1,
                (None, None) => r.priors_equal += 1,
                (m, t) => r.diverge(format!(
                    "{name} decisão {n} opção {}: prior Rust {}, Python {}",
                    option_name(j),
                    m.map_or("-".into(), hex),
                    t.map_or("-".into(), hex)
                )),
            }
        }

        // Cada simulação. Com a nota da rede de verdade os bits diferem: compara-se na tolerância dela.
        let soft = r.soft_mode;
        let eq = move |mine: f64, theirs: f64| {
            if soft {
                close(mine, theirs)
            } else {
                same(mine, theirs)
            }
        };
        let sims = rec["sims"].as_array().expect("sims");
        // Todas as simulações seguiram o caminho do Python (palavras sorteadas, opção, profundidade).
        let mut path_ok = collector.sims.len() == sims.len();
        if collector.sims.len() != sims.len() {
            r.diverge(format!(
                "{name} decisão {n}: {} simulações no Rust, {} no Python",
                collector.sims.len(),
                sims.len()
            ));
        }
        for (i, (mine, theirs)) in collector.sims.iter().zip(sims).enumerate() {
            r.sims += 1;
            let mut check = |what: &str, ok: bool, mine: String, theirs: String| {
                r.sim_fields += 1;
                if ok {
                    r.sim_fields_equal += 1;
                } else {
                    r.diverge(format!(
                        "{name} decisão {n} simulação {i}: {what} Rust {mine}, Python {theirs}"
                    ));
                }
            };
            let w = theirs["w"].as_array().expect("w");
            let (w0, w1) = (
                w[0].as_u64().unwrap_or(u64::MAX),
                w[1].as_u64().unwrap_or(u64::MAX),
            );
            check(
                "palavras da busca",
                mine.words == (w0, w1),
                format!("{:?}", mine.words),
                format!("({w0}, {w1})"),
            );
            // As palavras da regra de bolso do time: as dela na lista `ag`, ou nenhuma gasta.
            let theirs_agent = theirs["ag"]
                .as_array()
                .and_then(|l| l.iter().find(|a| a[0].as_u64() == Some(agent_index)))
                .map(|a| {
                    (
                        a[1].as_u64().unwrap_or(u64::MAX),
                        a[2].as_u64().unwrap_or(u64::MAX),
                    )
                });
            let agent_ok = theirs_agent.map_or(mine.agent.0 == mine.agent.1, |t| t == mine.agent);
            check(
                "palavras da regra de bolso",
                agent_ok,
                format!("{:?}", mine.agent),
                format!("{theirs_agent:?}"),
            );
            path_ok &= agent_ok
                && mine.words == (w0, w1)
                && mine.child == theirs["child"].as_u64().map(|c| c as usize)
                && Some(mine.depth as u64) == theirs["depth"].as_u64();
            check(
                "opção da raiz",
                mine.child == theirs["child"].as_u64().map(|c| c as usize),
                format!("{:?}", mine.child),
                theirs["child"].to_string(),
            );
            check(
                "profundidade",
                Some(mine.depth as u64) == theirs["depth"].as_u64(),
                mine.depth.to_string(),
                theirs["depth"].to_string(),
            );
            // Com a rede, cada folha é `[nota, palavras da folha antes, depois]`.
            let leaves: Vec<Option<f64>> = theirs["leaves"]
                .as_array()
                .expect("leaves")
                .iter()
                .map(|l| if l.is_array() { bits(&l[0]) } else { bits(l) })
                .collect();
            check(
                "folhas",
                leaves.len() == mine.leaves.len()
                    && leaves
                        .iter()
                        .zip(&mine.leaves)
                        .all(|(t, m)| t.is_some_and(|t| eq(*m, t))),
                format!(
                    "{:?}",
                    mine.leaves.iter().map(|v| hex(*v)).collect::<Vec<_>>()
                ),
                theirs["leaves"].to_string(),
            );
            check(
                "valor",
                bits(&theirs["v"]).is_some_and(|t| eq(mine.value, t)),
                hex(mine.value),
                theirs["v"].to_string(),
            );
        }

        // A folha hybrid, folha a folha: as palavras da regra de bolso da folha e como chegou à nota.
        if let Some(judges) = self.judges.as_ref() {
            let seen = &judges[team].seen;
            for (k, l) in seen.iter().enumerate() {
                r.leaves += 1;
                match l.reach {
                    Reach::Already => r.leaves_already += 1,
                    Reach::Played => r.leaves_played += 1,
                    Reach::Over => r.leaves_over += 1,
                }
                if l.words == l.theirs {
                    r.leaves_words_equal += 1;
                } else if !soft || path_ok {
                    r.diverge(format!(
                        "{name} decisão {n} folha {k}: palavras da folha Rust {:?}, Python {:?}",
                        l.words, l.theirs
                    ));
                }
                // O fim de jogo vale exatamente -1 ou 1, e a rede nunca dá isso.
                let python_over = l.note.abs() == 1.0;
                if (l.reach == Reach::Over) != python_over && (!soft || path_ok) {
                    r.diverge(format!(
                        "{name} decisão {n} folha {k}: fim de jogo? Rust {:?}, nota do Python {}",
                        l.reach,
                        hex(l.note)
                    ));
                }
                if soft && path_ok {
                    r.leaves_compared += 1;
                    let diff = (l.mine - l.note).abs() / l.note.abs().max(1.0);
                    r.leaf_worst = r.leaf_worst.max(diff);
                    if diff <= NET_TOLERANCE {
                        r.leaves_close += 1;
                    } else {
                        r.diverge(format!(
                            "{name} decisão {n} folha {k}: nota da rede Rust {} Python {} (diferença {diff:.2e})",
                            l.mine, l.note
                        ));
                    }
                }
            }
        }
        if soft {
            if path_ok {
                r.decisions_same_path += 1;
            } else {
                r.decisions_other_path += 1;
            }
        }

        // As estatísticas de cada opção e da raiz.
        let stats = self.search.root_stats();
        for (j, theirs) in rec["stats"].as_array().expect("stats").iter().enumerate() {
            r.options += 1;
            let mine = stats.get(j).copied().flatten();
            let theirs_stat = theirs.as_array().map(|s| {
                (
                    s[0].as_u64().unwrap_or(u64::MAX),
                    bits(&s[1]).unwrap_or(f64::NAN),
                    bits(&s[2]).unwrap_or(f64::NAN),
                )
            });
            let equal = match (mine, theirs_stat) {
                (None, None) => true,
                (Some(m), Some((v, t, sq))) => {
                    u64::from(m.visits) == v && eq(m.total, t) && eq(m.total_sq, sq)
                }
                _ => false,
            };
            if equal {
                r.options_equal += 1;
            } else {
                r.diverge(format!(
                    "{name} decisão {n} opção {}: visitas/soma/quadrados Rust {:?}, Python {theirs}",
                    option_name(j),
                    mine.map(|m| (m.visits, hex(m.total), hex(m.total_sq)))
                ));
            }
        }
        let root_total = self.search.root_total();
        let theirs_root = &rec["root"];
        let root_equal = theirs_root[0].as_u64() == Some(u64::from(root_total.visits))
            && bits(&theirs_root[1]).is_some_and(|t| eq(root_total.total, t))
            && bits(&theirs_root[2]).is_some_and(|t| eq(root_total.total_sq, t));
        r.options += 1;
        if root_equal {
            r.options_equal += 1;
        } else {
            r.diverge(format!(
                "{name} decisão {n} raiz: Rust ({}, {}, {}), Python {theirs_root}",
                root_total.visits,
                hex(root_total.total),
                hex(root_total.total_sq)
            ));
        }

        // O filho mais robusto e o lance depois da trava.
        for (what, mine, theirs) in [
            ("filho mais robusto", outcome.best, &rec["best"]),
            ("lance depois da trava", outcome.selected, &rec["selected"]),
        ] {
            r.chosen += 1;
            if theirs.as_u64() == Some(mine as u64) {
                r.chosen_equal += 1;
            } else {
                r.diverge(format!(
                    "{name} decisão {n}: {what} Rust {} Python {theirs}",
                    option_name(mine.min(legal.len() - 1))
                ));
                if soft && what == "lance depois da trava" {
                    // As duas opções, vistas pelo Python e pelo Rust: visitas e média do prêmio.
                    let python = |j: usize| {
                        rec["stats"][j].as_array().map(|s| {
                            let visits = s[0].as_u64().unwrap_or(0);
                            (
                                visits,
                                bits(&s[1]).unwrap_or(f64::NAN) / visits.max(1) as f64,
                            )
                        })
                    };
                    let rust =
                        |j: usize| {
                            stats.get(j).copied().flatten().map(|m| {
                                (u64::from(m.visits), m.total / f64::from(m.visits.max(1)))
                            })
                        };
                    let theirs_pick = theirs.as_u64().unwrap_or(0) as usize;
                    let gap = match (python(theirs_pick), python(mine)) {
                        (Some(a), Some(b)) => (a.1 - b.1).abs(),
                        _ => f64::INFINITY,
                    };
                    if gap <= NET_TOLERANCE {
                        r.moved_by_tie += 1;
                    }
                    r.moved.push(format!(
                        "{name} decisão {n}: Python {} (visitas, média {:?}), Rust {} ({:?}); no Python a diferença das médias é {gap:.2e}; no Rust {:?} e {:?}",
                        option_name(theirs_pick.min(legal.len() - 1)),
                        python(theirs_pick),
                        option_name(mine.min(legal.len() - 1)),
                        python(mine),
                        rust(theirs_pick),
                        rust(mine)
                    ));
                }
            }
        }
        if outcome.best != outcome.selected {
            r.lock_changed += 1;
        }

        // As palavras que a regra de bolso do time gastou na decisão inteira.
        let theirs_agent = rec["ag"]
            .as_array()
            .and_then(|l| l.iter().find(|a| a[0].as_u64() == Some(agent_index)))
            .map(|a| {
                (
                    a[1].as_u64().unwrap_or(u64::MAX),
                    a[2].as_u64().unwrap_or(u64::MAX),
                )
            });
        let ok = theirs_agent.map_or(before == after, |t| t == (before, after));
        if !ok {
            r.diverge(format!(
                "{name} decisão {n}: palavras da regra de bolso na decisão Rust ({before}, {after}), Python {theirs_agent:?}"
            ));
        }
    }
}

impl Agent for Replay<'_> {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        let decisions = self.decisions;
        let rec = &decisions[self.tape.played()];
        if rec["tipo"] == "search" && rec["kind"] == "CARD" {
            let mut legal = Vec::new();
            hand_keys(
                &st.heroes[hero as usize].hand,
                goa2::engine::phases::planning_open_for_second_card(game, st, hero),
                &mut legal,
            );
            let owned = [hero];
            let root = Root {
                kind: RootKind::Card { hero },
                owned: &owned,
                owner: hero,
            };
            self.search_decision(game, st, rec, root, &legal);
        }
        self.tape.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        let decisions = self.decisions;
        let rec = &decisions[self.tape.played()];
        if rec["tipo"] == "search" && rec["kind"] == "INPUT" {
            let mut legal = Vec::new();
            request_keys(ask.request, &mut legal);
            let root = Root {
                kind: RootKind::Input {
                    kind: ask.request.kind,
                    player: ask.request.player,
                },
                owned: ask.owned,
                owner: ask.owner,
            };
            self.search_decision(game, st, rec, root, &legal);
        }
        self.tape.answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// A regra de bolso de um time, como a do Python: `HeuristicAgent(semente_de_ambiente,
/// live_hints=True)`, sem `try_upgrades` (o upgrade tem agente à parte). `memos`: os cadernos de
/// texto da partida (globais do processo no Python, de onde todos os agentes bebem).
fn team_thumb(game: &Game, seed: &str, memos: &Memos) -> Thumb {
    let config = Config {
        try_upgrades: false,
        ..Config::production()
    };
    Thumb::for_team_sharing(game, &decimal_to_be(seed), config, memos.clone())
}

/// A nota que a folha da busca dá.
#[derive(Copy, Clone, PartialEq)]
enum Leaves {
    /// A de material (prova 1).
    Material,
    /// A folha hybrid com a nota da rede **gravada** (prova 2): a regra de bolso da folha, a
    /// fronteira estável e o gerador da folha são os do Rust; só a conta da rede é do Python.
    Notes,
    /// A folha hybrid com a rede do Rust (prova 3).
    Net,
}

fn follow(file: &str, expected_games: usize, leaves: Leaves) -> Report {
    follow_with(file, expected_games, leaves, |_| (), None).0
}

/// Os pesos de produção da rede (h3-b), carregados uma vez.
fn weights() -> Arc<Net> {
    static NET: std::sync::OnceLock<Arc<Net>> = std::sync::OnceLock::new();
    Arc::clone(NET.get_or_init(|| {
        Arc::new(Net::load(&fixtures().join("../rede/h3-b.goa2net")).expect("rede"))
    }))
}

/// A folha hybrid de um time, com a nota que `leaves` pede.
fn hybrid_judge(game: &Game, env: &str, leaves: Leaves, memos: &Memos) -> Judge {
    let source = if leaves == Leaves::Net {
        let schemas = Schemas::load(&fixtures().join("../rede")).expect("esquemas");
        let translator = Translator::new(&schemas).expect("tradutor");
        Source::Net(Box::new(
            NetValue::new(weights(), translator).expect("os esquemas da rede"),
        ))
    } else {
        Source::Feed(None)
    };
    Judge::new(team_thumb(game, env, memos), source)
}

/// `follow` com a configuração mexida; com `errors`, os erros da busca voltam em vez de divergir.
fn follow_with(
    file: &str,
    expected_games: usize,
    leaves: Leaves,
    tweak: impl Fn(&mut SearchConfig),
    errors: Option<()>,
) -> (Report, Vec<SearchError>) {
    let heroes = heroes();
    let games = lines(file);
    let mut total = Report::default();
    let mut failed = Vec::new();
    for rec in &games[1..] {
        let name = rec["name"].as_str().expect("nome");
        let (game, mut st, _) = start(&heroes, rec);
        let memos = Memos::new(&game);
        let decisions = rec["decisions"].as_array().expect("decisões");
        let seeds = &rec["seeds"];
        let text = |k: &str| seeds[k].as_str().expect("semente").to_string();
        let iterations = rec["iterations"].as_u64().expect("simulações") as u32;
        let mut cfg = SearchConfig::production(iterations);
        tweak(&mut cfg);
        let mut replay = Replay {
            tape: Tape::new(decisions.iter().map(recorded).collect()),
            decisions,
            name,
            seeds: [
                decimal_to_be(&text("RED_SEARCH")),
                decimal_to_be(&text("BLUE_SEARCH")),
            ],
            thumbs: [
                team_thumb(&game, &text("RED_ENVIRONMENT"), &memos),
                team_thumb(&game, &text("BLUE_ENVIRONMENT"), &memos),
            ],
            search: Search::new(),
            cfg,
            judges: (leaves != Leaves::Material).then(|| {
                [
                    hybrid_judge(&game, &text("RED_ENVIRONMENT"), leaves, &memos),
                    hybrid_judge(&game, &text("BLUE_ENVIRONMENT"), leaves, &memos),
                ]
            }),
            errors: errors.map(|()| Vec::new()),
            report: Report {
                soft_mode: leaves == Leaves::Net,
                ..Report::default()
            },
        };
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        let mut log = MoveLog::default();
        let outcome = play(&game, &mut st, &mut replay, limits, &mut log);
        assert!(
            replay.tape.mismatches.is_empty(),
            "{file} {name}: {}",
            replay.tape.mismatches.join("\n")
        );
        outcome.unwrap_or_else(|e| panic!("{file} {name}: {e}"));
        total.merge(replay.report);
        failed.extend(replay.errors.unwrap_or_default());
    }
    assert_eq!(games.len() - 1, expected_games, "{file}");
    (total, failed)
}

#[test]
fn the_config_is_the_recorded_one() {
    for rec in &lines("busca-material.jsonl.gz")[1..] {
        let cfg = SearchConfig::production(rec["iterations"].as_u64().unwrap() as u32);
        let c = &rec["config"];
        let f = |k: &str| bits(&c[k]).unwrap_or_else(|| panic!("{k}: {}", c[k]));
        assert_eq!(c["iterations"].as_u64(), Some(u64::from(cfg.iterations)));
        assert_eq!(f("uct_c"), cfg.uct_c);
        assert_eq!(f("puct_c"), cfg.puct_c);
        assert_eq!(Some(f("root_puct_c")), cfg.root_puct_c);
        assert_eq!(f("widening_c"), cfg.widening_c);
        assert_eq!(f("widening_alpha"), cfg.widening_alpha);
        assert_eq!(Some(f("root_widening_c")), cfg.root_widening_c);
        assert_eq!(Some(f("root_widening_alpha")), cfg.root_widening_alpha);
        assert_eq!(
            c["cutoff_limit"].as_u64(),
            Some(u64::from(cfg.cutoff_rounds))
        );
        assert_eq!(c["cutoff_unit"], "ROUNDS");
        assert_eq!(c["leaf_mode"], "BOUNDED_CONTINUATION");
        assert_eq!(
            c["max_advance_steps"].as_u64(),
            Some(u64::from(cfg.max_advance_steps))
        );
        assert_eq!(
            c["max_advance_transitions"].as_u64(),
            Some(u64::from(cfg.max_advance_transitions))
        );
        assert_eq!(
            c["max_forced_decisions"].as_u64(),
            Some(u64::from(cfg.max_forced_decisions))
        );
        assert_eq!(c["use_prior"], cfg.use_prior);
    }
}

#[test]
fn decimal_seeds_become_the_python_integers() {
    assert_eq!(decimal_to_be("0"), [0]);
    assert_eq!(decimal_to_be("255"), [255]);
    assert_eq!(decimal_to_be("256"), [1, 0]);
    assert_eq!(
        decimal_to_be("340282366920938463463374607431768211455"),
        [0xff; 16]
    );
}

fn show(label: &str, r: &Report) {
    eprintln!(
        "{label}: {} decisões de busca ({} simuladas, {} de um lance só, {} com o favorito sozinho), \
         {} simulações ({} de {} campos iguais), {} de {} priors iguais, {} de {} opções e raízes \
         iguais, {} de {} lances iguais ({} em que a trava trocou o filho mais robusto), {} divergências; \
         {:.2} s de busca",
        r.decisions,
        r.simulated,
        r.skipped_singleton,
        r.skipped_settled,
        r.sims,
        r.sim_fields_equal,
        r.sim_fields,
        r.priors_equal,
        r.priors,
        r.options_equal,
        r.options,
        r.chosen_equal,
        r.chosen,
        r.lock_changed,
        r.diverged.len(),
        r.spent.as_secs_f64()
    );
}

/// No Linux a conta é a mesma bit a bit: qualquer divergência falha; em outro sistema só se mostra.
fn judge(r: &Report, decisions: u32) {
    if cfg!(target_os = "linux") {
        assert!(r.diverged.is_empty(), "{}", r.diverged.join("\n"));
        assert_eq!(r.decisions, decisions);
        assert_eq!(r.sim_fields, r.sim_fields_equal);
    } else {
        for d in &r.diverged {
            eprintln!("{d}");
        }
    }
}

/// A prova 1: a busca com a nota de material, nas 5 partidas gravadas.
#[test]
fn proof_1_the_material_search_matches_python_decision_by_decision() {
    let r = follow("busca-material.jsonl.gz", 5, Leaves::Material);
    show("prova 1", &r);
    judge(&r, 307);
}

/// A prova 2: a busca com a folha hybrid de produção, com a nota da rede **gravada** (a conta da
/// rede fica de fora; ela é a prova 3), nas 5 partidas da rede. A fronteira estável, a regra de bolso
/// da folha (com o gerador semeado como o do Python e vivo a partida inteira), a árvore, o sorteio,
/// a trava e a regra de bolso jogando por todos têm de dar o mesmo que o Python com a rede: as
/// palavras que o gerador da folha gasta em cada folha, o fim de jogo (nota exata de -1 ou 1) e os
/// bits de tudo o que a prova 1 confere.
#[test]
fn proof_2_the_hybrid_leaf_with_the_recorded_net_notes_matches_python() {
    let r = follow("busca-rede.jsonl.gz", 5, Leaves::Notes);
    show("prova 2", &r);
    eprintln!(
        "prova 2: {} folhas ({} já na fronteira, {} jogadas até a fronteira, {} de fim de jogo); \
         {} com as palavras da regra de bolso da folha iguais",
        r.leaves, r.leaves_already, r.leaves_played, r.leaves_over, r.leaves_words_equal
    );
    judge(&r, 357);
    if cfg!(target_os = "linux") {
        assert_eq!(r.leaves, r.leaves_words_equal);
        assert!(r.leaves_played > 0 && r.leaves_already > 0);
    }
}

/// A prova 3: a mesma busca com a rede **do Rust** no lugar da nota gravada. A nota da rede difere
/// da do PyTorch na tolerância dela (`rede.json`), então os bits da árvore não batem; o que se
/// confere é cada folha dentro da tolerância e o lance escolhido. Cada decisão em que o lance sai
/// diferente é listada, com as visitas e a média de cada opção; só vale um empate em que as médias
/// diferem menos que a tolerância da rede.
#[test]
fn proof_3_the_hybrid_leaf_with_the_rust_net_picks_the_same_moves() {
    let r = follow("busca-rede.jsonl.gz", 5, Leaves::Net);
    show("prova 3", &r);
    eprintln!(
        "prova 3: {} folhas ({} já na fronteira, {} jogadas até a fronteira, {} de fim de jogo), \
         {} com as palavras da regra de bolso da folha iguais; {} decisões seguiram o caminho do \
         Python, {} saíram dele; {} folhas comparadas, {} dentro da tolerância, pior diferença {:.2e}",
        r.leaves,
        r.leaves_already,
        r.leaves_played,
        r.leaves_over,
        r.leaves_words_equal,
        r.decisions_same_path,
        r.decisions_other_path,
        r.leaves_compared,
        r.leaves_close,
        r.leaf_worst
    );
    for m in &r.moved {
        eprintln!("prova 3, lance diferente: {m}");
    }
    for d in r.soft.iter().take(40) {
        eprintln!("prova 3, divergência: {d}");
    }
    eprintln!(
        "prova 3: {} lances diferentes, {} explicados pelo empate",
        r.moved.len(),
        r.moved_by_tie
    );
    assert_eq!(r.decisions, 357);
    assert_eq!(r.leaves_compared, r.leaves_close);
    assert_eq!(r.moved.len() as u32, r.moved_by_tie);
}

/// O que o Python faz num laço: a guarda dispara, o erro sobe pela busca e derruba a decisão (e,
/// no gerador, a partida), sem uma jogada de reserva. Aqui o teto de voltas do laço de uma
/// simulação vai a 1, o que toda simulação estoura: cada decisão simulada volta com
/// `AdvanceLimit`, nunca com um lance.
#[test]
fn a_runaway_simulation_aborts_the_decision_with_an_error() {
    let (r, errors) = follow_with(
        "busca-material.jsonl.gz",
        5,
        Leaves::Material,
        |cfg| cfg.max_advance_steps = 1,
        Some(()),
    );
    assert!(r.diverged.is_empty() || r.diverged.iter().all(|d| !d.contains("a busca falhou")));
    assert!(!errors.is_empty(), "nenhuma busca estourou o teto");
    assert!(
        errors
            .iter()
            .all(|e| matches!(e, SearchError::AdvanceLimit { .. })),
        "{errors:?}"
    );
}

/// O `Tape` que liga os números do pedido (a regra de bolso do time os lê nas posições guardadas).
struct Numbered(Tape);

impl Agent for Numbered {
    fn plan(&mut self, game: &Game, st: &State, hero: u8) -> Plan {
        self.0.plan(game, st, hero)
    }

    fn answer(&mut self, game: &Game, st: &State, ask: &Ask<'_>) -> Option<Answer> {
        self.0.answer(game, st, ask)
    }

    fn wants_numbers(&self) -> bool {
        true
    }
}

/// Guarda o estado de cada decisão de planejamento, com o herói que decide.
struct Positions(Vec<(State, u8)>);

impl goa2_bot::Observer for Positions {
    fn decision(&mut self, _game: &Game, st: &State, mv: &goa2_bot::agent::Move) {
        if let goa2_bot::agent::Move::Plan { hero, .. } = mv {
            self.0.push((st.clone(), *hero));
        }
    }
}

/// Guarda o estado de toda decisão (planejamento e pedido), com a decisão da busca que ela é.
struct Everything(Vec<(State, goa2_bot::search::Decision, u8)>);

impl goa2_bot::Observer for Everything {
    fn decision(&mut self, game: &Game, st: &State, mv: &goa2_bot::agent::Move) {
        use goa2_bot::agent::Move;
        use goa2_bot::search::Decision;
        match *mv {
            Move::Plan { hero, .. } => {
                let window = goa2::engine::phases::planning_open_for_second_card(game, st, hero);
                self.0
                    .push((st.clone(), Decision::Card { hero, window }, hero));
            }
            // A busca só ramifica onde a escolha está nas opções (o upgrade e os pedidos sem opção
            // não são decisão dela).
            Move::Input { hero, kind, .. } => {
                if kind != goa2::engine::ReqKind::UpgradePhase
                    && st.request.as_ref().is_some_and(|r| !r.options.is_empty())
                {
                    self.0.push((st.clone(), Decision::Input, hero));
                }
            }
        }
    }
}

/// O fim de jogo no caminho da folha: numa partida completa gravada (o Python a jogou até o fim),
/// a folha hybrid, partindo das últimas decisões, chega ao fim de jogo antes da próxima fronteira
/// estável e dá exatamente -1 ou 1 sem pedir a rede; as outras chegam a uma fronteira e pedem.
#[test]
fn the_hybrid_leaf_scores_a_finished_game_without_the_net() {
    let heroes = heroes();
    let source = lines("regra-de-bolso.jsonl.gz");
    let rec = source[1..]
        .iter()
        .find(|g| g["name"] == "h-1v1-arien-brogan-completa")
        .expect("a partida completa");
    let (game, mut st, _) = start(&heroes, rec);
    let mut tape = Numbered(Tape::new(
        rec["decisions"]
            .as_array()
            .expect("decisões")
            .iter()
            .map(recorded)
            .collect(),
    ));
    let mut all = Everything(Vec::new());
    let limits = Limits {
        max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
        ..Limits::default()
    };
    play(&game, &mut st, &mut tape, limits, &mut all).expect("joga");
    assert_eq!(st.phase, goa2::domain::state::Phase::GameOver);
    let (mut over, mut asked) = (0, 0);
    for (state, decision, owner) in all.0.iter().rev().take(60) {
        let team = game.heroes[*owner as usize].team;
        let mut leaf = HybridLeaf::new(
            team_thumb(&game, "12345", &Memos::new(&game)),
            Source::Feed(Some(0.25)),
        );
        let at = LeafAt {
            game: &game,
            st: state,
            perspective: team,
            root_viewer: *owner,
            owner: *owner,
            decision: *decision,
        };
        let value = leaf.value(&at).expect("a folha");
        match leaf.last() {
            Some((Reach::Over, None)) => {
                over += 1;
                assert!(value == 1.0 || value == -1.0, "{value}");
            }
            Some((_, Some(_))) => {
                asked += 1;
                assert_eq!(value, 0.25);
            }
            other => panic!("{other:?}"),
        }
    }
    eprintln!(
        "fim de jogo: das últimas 60 decisões, {over} dão ±1 sem a rede e {asked} pedem a rede"
    );
    assert!(
        over > 0 && asked > 0,
        "{over} de fim de jogo, {asked} na rede"
    );
}

/// A régua da busca: simulações de 2 rodadas por segundo e milissegundos por decisão, num núcleo,
/// nas posições de planejamento que o Python mede em `tools/conferencia/bot/regua_busca.py` (as
/// mesmas três partidas da regra de bolso, as mesmas constantes de amostragem). A busca é a de
/// produção com a nota de material; a regra de bolso do time vive a passada inteira, como o agente
/// do Python. Rode num núcleo só:
/// `taskset -c 5 nice -n 19 cargo test --release -p goa2-bot --test search search_ruler -- --ignored --nocapture`.
#[test]
#[ignore = "régua: mede, não confere"]
fn search_ruler() {
    const GAMES: [&str; 3] = [
        "h-1v1-arien-brogan",
        "h-2v2-min-emmitt-dodger-mortimer",
        "h-3v3-razzle-min-gydion-nebkher-tali-emmitt",
    ];
    const STEP: usize = 2;
    const CAP: usize = 12;
    const PASSES: usize = 5;
    let heroes = heroes();
    let source = lines("regra-de-bolso.jsonl.gz");
    type Table = (String, Game, Vec<(State, u8)>);
    let mut tables: Vec<Table> = Vec::new();
    for name in GAMES {
        let rec = source[1..]
            .iter()
            .find(|g| g["name"] == name)
            .unwrap_or_else(|| panic!("a partida {name}"));
        let (game, mut st, _) = start(&heroes, rec);
        let mut tape = Numbered(Tape::new(
            rec["decisions"]
                .as_array()
                .expect("decisões")
                .iter()
                .map(recorded)
                .collect(),
        ));
        let mut all = Positions(Vec::new());
        let limits = Limits {
            max_rounds: rec["max_rounds"].as_u64().map(|r| r as u16),
            ..Limits::default()
        };
        play(&game, &mut st, &mut tape, limits, &mut all).expect("joga");
        let sample: Vec<_> = all.0.into_iter().step_by(STEP).take(CAP).collect();
        let size = rec["red"].as_array().expect("time").len();
        tables.push((format!("{size}v{size}"), game, sample));
    }
    let config = Config {
        try_upgrades: false,
        ..Config::production()
    };
    // Cada passada mede a mesma busca duas vezes, uma a seguir à outra: sem prazo nem pedido de
    // parar (o `Control` vazio, o caminho de antes do B11a) e com os dois ligados (um prazo de uma
    // hora e o sinal desligado), que é o custo da conferência a cada 8 passos do simulador.
    let stop = std::sync::atomic::AtomicBool::new(false);
    for iterations in [9u32, 16, 32] {
        let cfg = SearchConfig::production(iterations);
        let mut per_table: Vec<Vec<(f64, u32, u32, u32)>> = vec![Vec::new(); tables.len() * 2];
        for _ in 0..PASSES {
            for (t, (_, game, positions)) in tables.iter().enumerate() {
                for checked in [false, true] {
                    let mut search = Search::new();
                    let mut thumb = Thumb::for_team(game, &[9; 32], config);
                    let (mut secs, mut sims, mut searched) = (0.0, 0u32, 0u32);
                    for (st, hero) in positions {
                        let mut legal = Vec::new();
                        hand_keys(
                            &st.heroes[*hero as usize].hand,
                            goa2::engine::phases::planning_open_for_second_card(game, st, *hero),
                            &mut legal,
                        );
                        let owned = [*hero];
                        let query = Query {
                            game,
                            st,
                            root: Root {
                                kind: RootKind::Card { hero: *hero },
                                owned: &owned,
                                owner: *hero,
                            },
                            legal: &legal,
                            cfg: &cfg,
                            seed: &[5; 32],
                        };
                        let control = if checked {
                            Control {
                                deadline: Some(
                                    std::time::Instant::now() + Duration::from_secs(3600),
                                ),
                                cancel: Some(&stop),
                            }
                        } else {
                            Control::default()
                        };
                        let thumbs = Thumbs {
                            policy: &mut thumb,
                            root: None,
                        };
                        let t0 = std::time::Instant::now();
                        let out = search
                            .run_with(&query, thumbs, &mut Material, &mut (), control)
                            .expect("busca");
                        let dt = t0.elapsed().as_secs_f64();
                        secs += dt;
                        if out.simulations > 0 {
                            sims += out.simulations;
                            searched += 1;
                        }
                    }
                    per_table[t * 2 + usize::from(checked)].push((
                        secs,
                        sims,
                        searched,
                        positions.len() as u32,
                    ));
                }
            }
        }
        for (i, runs) in per_table.iter_mut().enumerate() {
            runs.sort_by(|a, b| a.0.total_cmp(&b.0));
            let (secs, sims, searched, positions) = runs[0];
            let median = runs[runs.len() / 2].0;
            eprintln!(
                "{} {iterations:>2} simulações{}: {positions} posições, {searched} buscadas, {sims} simulações; \
                 melhor passada {:.3} s ({:.1} simulações/s, {:.2} ms por posição), mediana {:.3} s",
                tables[i / 2].0,
                if i % 2 == 1 { " com prazo" } else { "" },
                secs,
                f64::from(sims) / secs,
                1e3 * secs / f64::from(positions),
                median
            );
        }
    }
}
