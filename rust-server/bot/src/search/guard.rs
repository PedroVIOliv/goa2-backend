//! As guardas contra laço da simulação: o resumo numérico do estado e os tetos.
//!
//! Referência: `ismcts/engine.py` (`_Fingerprint`, `_state_fingerprint`, `_SEEN_CHEAP`,
//! `_Simulator.advance`, `_check_advance_budget`, `_record_transition`).
//!
//! **O que o Python faz num laço.** Nenhuma guarda tem saída: a simulação levanta
//! `SearchProgressionError` (ou `SearchAdvanceLimitExceeded`), o erro sobe pela busca e pelo
//! agente e **derruba a partida** do gerador (não há volta para a regra de bolso). As guardas são:
//! (1) o mesmo planejamento do ambiente (estado, herói, janela) duas vezes no mesmo avanço;
//! (2) o mesmo pedido do ambiente (estado) duas vezes no mesmo avanço; (3) um avanço da sessão que
//! volta ao mesmo estado; (4) a mesma decisão forçada duas vezes no caminho (e no mais de 256);
//! (5) mais de 1024 transições num avanço; (6) mais de 10.000 voltas do laço numa simulação.
//!
//! **O resumo.** O Python serializa o estado inteiro só quando o resumo barato já foi visto antes
//! na simulação (a serialização era um quinto de cada simulação, e as guardas quase nunca
//! reencontram um estado): o `_Fingerprint(cheap, full)` só é igual a outro se os dois têm o
//! `full`, ou seja, um laço de verdade é pego um ciclo depois do que seria com a serialização
//! eager. Aqui é o mesmo: `cheap` é um hash de 64 bits dos campos baratos; `full` é um hash de 64
//! bits do `Debug` do estado inteiro (escrito direto no hasher, sem alocar), calculado só na
//! segunda vez que o `cheap` aparece. Dois resumos só são iguais com os dois hashes iguais.
//!
//! O motor Rust roda a pilha até o próximo pedido numa chamada só (o `session.advance` do Python
//! volta a cada ação concluída ou mudança de fase), então as contagens de transição são menores
//! que as do Python no mesmo jogo; os tetos só decidem o que fazer num laço, e laço o motor
//! sensato não faz.

use super::SearchError;
use goa2::domain::state::State;
use std::collections::HashSet;
use std::fmt::{self, Write as _};
use std::hash::{DefaultHasher, Hash, Hasher};

/// O resumo de um estado: `cheap` sempre, `full` só quando o `cheap` já tinha sido visto.
#[derive(Copy, Clone, Debug)]
pub(crate) struct Fingerprint {
    cheap: u64,
    full: Option<u64>,
}

impl PartialEq for Fingerprint {
    /// Igual só com o `full` dos dois presente e igual (e o `cheap` também).
    fn eq(&self, other: &Fingerprint) -> bool {
        self.cheap == other.cheap && self.full.is_some() && self.full == other.full
    }
}

/// Escreve o `Debug` do estado direto num hasher.
struct HashWriter(DefaultHasher);

impl fmt::Write for HashWriter {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.0.write(s.as_bytes());
        Ok(())
    }
}

/// `_cheap_state_key`: os campos baratos (fase, rodada, turno, o topo da pilha, onde está cada
/// entidade, a mão e o ouro de cada herói...), em hash.
fn cheap_key(st: &State) -> u64 {
    let mut h = DefaultHasher::new();
    (st.phase as u8).hash(&mut h);
    st.round.hash(&mut h);
    st.turn.hash(&mut h);
    st.next_entity_id.hash(&mut h);
    st.stack.len().hash(&mut h);
    st.stack
        .last()
        .map(|f| std::mem::discriminant(&f.step))
        .hash(&mut h);
    st.active_effects.len().hash(&mut h);
    st.current_actor.hash(&mut h);
    st.resolution_owner.hash(&mut h);
    st.lives.hash(&mut h);
    st.pos.hash(&mut h);
    st.pending_inputs.len().hash(&mut h);
    for hero in st.heroes.iter() {
        hero.hand.len().hash(&mut h);
        hero.discard.len().hash(&mut h);
        hero.played.len().hash(&mut h);
        hero.gold.hash(&mut h);
        hero.level.hash(&mut h);
        hero.current.hash(&mut h);
    }
    match &st.request {
        Some(r) => (r.kind as u8, r.options.len(), r.can_skip).hash(&mut h),
        None => 0u8.hash(&mut h),
    }
    h.finish()
}

/// O estado inteiro, em hash (o `model_dump_json` sem o tabuleiro do Python).
fn full_key(st: &State) -> u64 {
    let mut w = HashWriter(DefaultHasher::new());
    // `write!` num `fmt::Write` só falha se o escritor falhar, e este não falha.
    let _ = write!(w, "{st:?}");
    w.0.finish()
}

/// O estado dos tetos e das guardas de uma simulação. Os vetores são reaproveitados.
#[derive(Debug, Default)]
pub(crate) struct Guard {
    seen_cheap: HashSet<u64>,
    /// Voltas do laço de `advance` nesta simulação (`advance_steps`).
    steps: u32,
    /// Transições do avanço em curso (`_current_advance_transitions`).
    transitions: u32,
    /// O que este avanço já viu (zerados a cada `advance`).
    planning: Vec<(Fingerprint, u8, bool)>,
    inputs: Vec<Fingerprint>,
    /// As decisões forçadas do caminho da descida e as da continuação (cada uma com o seu conjunto).
    forced_path: Vec<Fingerprint>,
    forced_rollout: Vec<Fingerprint>,
    pub(crate) max_steps: u32,
    pub(crate) max_transitions: u32,
    pub(crate) max_forced: u32,
}

impl Guard {
    /// Os bytes que os espaços da guarda seguram (a capacidade reservada). O conjunto de resumos
    /// vistos cresce no máximo até `max_steps` entradas por simulação.
    pub(crate) fn bytes(&self) -> usize {
        use std::mem::size_of;
        // Uma entrada do `HashSet` pesa o `u64` mais o byte de controle da tabela.
        self.seen_cheap.capacity() * (size_of::<u64>() + 1)
            + self.planning.capacity() * size_of::<(Fingerprint, u8, bool)>()
            + (self.inputs.capacity()
                + self.forced_path.capacity()
                + self.forced_rollout.capacity())
                * size_of::<Fingerprint>()
    }

    /// Uma simulação nova (`_Simulator.__init__`): os resumos baratos vistos e as voltas zeram.
    pub(crate) fn begin_sim(&mut self) {
        self.seen_cheap.clear();
        self.steps = 0;
        self.transitions = 0;
        self.forced_path.clear();
    }

    /// Um avanço novo (`advance`): as transições e o que ele viu zeram.
    pub(crate) fn begin_advance(&mut self) {
        self.transitions = 0;
        self.planning.clear();
        self.inputs.clear();
    }

    /// Uma continuação nova (`_rollout`): as decisões forçadas dela zeram.
    pub(crate) fn begin_rollout(&mut self) {
        self.forced_rollout.clear();
    }

    /// `_check_advance_budget`: uma volta do laço.
    pub(crate) fn step(&mut self) -> Result<(), SearchError> {
        if self.steps >= self.max_steps {
            return Err(SearchError::AdvanceLimit {
                steps: self.max_steps,
            });
        }
        self.steps += 1;
        Ok(())
    }

    /// `_record_transition`: uma transição do avanço (planejamento do ambiente, resposta, pilha).
    pub(crate) fn transition(&mut self, st: &State) -> Result<(), SearchError> {
        self.transitions += 1;
        if self.transitions > self.max_transitions {
            return Err(progress("advance transition limit exceeded", st));
        }
        Ok(())
    }

    /// `_state_fingerprint`.
    pub(crate) fn fingerprint(&mut self, st: &State) -> Fingerprint {
        let cheap = cheap_key(st);
        let full = if self.seen_cheap.insert(cheap) {
            None
        } else {
            Some(full_key(st))
        };
        Fingerprint { cheap, full }
    }

    /// O planejamento do ambiente de `hero` já foi visto neste avanço?
    pub(crate) fn repeated_planning(&mut self, fp: Fingerprint, hero: u8, window: bool) -> bool {
        let seen = self
            .planning
            .iter()
            .any(|(f, h, w)| *f == fp && *h == hero && *w == window);
        if !seen {
            self.planning.push((fp, hero, window));
        }
        seen
    }

    /// O pedido do ambiente já foi visto neste avanço?
    pub(crate) fn repeated_input(&mut self, fp: Fingerprint) -> bool {
        let seen = self.inputs.contains(&fp);
        if !seen {
            self.inputs.push(fp);
        }
        seen
    }

    /// Uma decisão forçada (sem ramo: a mão vazia, o pedido sem opção): a mesma duas vezes no
    /// caminho, ou mais que o teto, é laço. `rollout` escolhe o conjunto da continuação em vez do
    /// do caminho da descida (cada um tem o seu, como no Python).
    pub(crate) fn forced(
        &mut self,
        fp: Fingerprint,
        rollout: bool,
        st: &State,
    ) -> Result<(), SearchError> {
        let set = if rollout {
            &mut self.forced_rollout
        } else {
            &mut self.forced_path
        };
        if set.contains(&fp) {
            return Err(progress("repeated forced decision", st));
        }
        if set.len() >= self.max_forced as usize {
            return Err(progress("forced decision limit exceeded", st));
        }
        set.push(fp);
        Ok(())
    }
}

/// `SearchProgressionError`: onde a simulação estava quando a guarda disparou.
pub(crate) fn progress(reason: &'static str, st: &State) -> SearchError {
    SearchError::Progression {
        reason,
        phase: st.phase.name(),
        round: st.round,
        turn: st.turn,
        stack_depth: st.stack.len(),
        top_step: st
            .stack
            .last()
            .map(|f| format!("{:?}", f.step).chars().take(80).collect()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fp(cheap: u64, full: Option<u64>) -> Fingerprint {
        Fingerprint { cheap, full }
    }

    fn tiny_state() -> State {
        let heroes = goa2::data::heroes().expect("heróis");
        let (_, st) = crate::create(
            &heroes,
            "forgotten_island",
            &["Arien"],
            &["Brogan"],
            goa2::domain::state::GameType::Long,
            1,
        )
        .expect("partida");
        st
    }

    #[test]
    fn the_same_state_is_caught_on_the_third_look_and_a_changed_one_is_not() {
        let mut g = Guard::default();
        let mut st = tiny_state();
        let (a, b, c) = (g.fingerprint(&st), g.fingerprint(&st), g.fingerprint(&st));
        assert_ne!(a, b, "a primeira vez só tem o resumo barato");
        assert_eq!(b, c);
        st.heroes[0].gold += 1;
        let d = g.fingerprint(&st);
        assert_ne!(d, c, "o ouro mudou");
        // O estado igual no hash barato, mas diferente por dentro (o `Debug` pega o que o barato
        // não olha): o ciclo de ouro é igual, mas um campo fora do resumo barato mudou.
        let mut other = tiny_state();
        other.heroes[0].wish_cast_count += 1;
        let e1 = g.fingerprint(&other);
        let e2 = g.fingerprint(&other);
        let base = g.fingerprint(&tiny_state());
        assert_ne!(e2, base);
        let _ = e1;
    }

    #[test]
    fn a_fingerprint_equals_another_only_with_both_full_hashes() {
        assert_ne!(
            fp(1, None),
            fp(1, None),
            "o resumo barato sozinho não prova nada"
        );
        assert_ne!(fp(1, Some(7)), fp(1, None));
        assert_ne!(fp(1, Some(7)), fp(1, Some(8)));
        assert_ne!(fp(1, Some(7)), fp(2, Some(7)));
        assert_eq!(fp(1, Some(7)), fp(1, Some(7)));
    }

    #[test]
    fn a_repeated_input_is_caught_on_the_third_sight() {
        let mut g = Guard::default();
        // Terceira vez do mesmo estado: o primeiro resumo é barato (`full` vazio), o segundo
        // já traz o `full` e entra no conjunto, o terceiro é igual a ele.
        let (a, b, c) = (fp(5, None), fp(5, Some(9)), fp(5, Some(9)));
        assert!(!g.repeated_input(a));
        assert!(!g.repeated_input(b));
        assert!(g.repeated_input(c));
        g.begin_advance();
        assert!(!g.repeated_input(c), "o avanço seguinte recomeça");
    }

    #[test]
    fn the_planning_guard_keys_on_hero_and_window() {
        let mut g = Guard::default();
        let f = fp(3, Some(1));
        assert!(!g.repeated_planning(f, 0, false));
        assert!(!g.repeated_planning(f, 1, false));
        assert!(!g.repeated_planning(f, 0, true));
        assert!(g.repeated_planning(f, 0, false));
    }

    #[test]
    fn the_step_and_forced_ceilings_count() {
        let mut g = Guard {
            max_steps: 2,
            ..Guard::default()
        };
        g.begin_sim();
        assert!(g.step().is_ok());
        assert!(g.step().is_ok());
        assert!(matches!(
            g.step(),
            Err(SearchError::AdvanceLimit { steps: 2 })
        ));
        g.begin_sim();
        assert!(g.step().is_ok(), "uma simulação nova zera as voltas");
    }

    #[test]
    fn forced_decisions_repeat_or_run_out_per_set() {
        let st = tiny_state();
        let mut g = Guard {
            max_forced: 2,
            ..Guard::default()
        };
        assert!(g.forced(fp(1, Some(1)), false, &st).is_ok());
        assert!(matches!(
            g.forced(fp(1, Some(1)), false, &st),
            Err(SearchError::Progression {
                reason: "repeated forced decision",
                ..
            })
        ));
        // A continuação tem o conjunto dela.
        assert!(g.forced(fp(1, Some(1)), true, &st).is_ok());
        assert!(g.forced(fp(2, Some(2)), false, &st).is_ok());
        assert!(matches!(
            g.forced(fp(3, Some(3)), false, &st),
            Err(SearchError::Progression {
                reason: "forced decision limit exceeded",
                ..
            })
        ));
        g.begin_sim();
        assert!(
            g.forced(fp(3, Some(3)), false, &st).is_ok(),
            "o caminho zera a cada simulação"
        );
    }
}
