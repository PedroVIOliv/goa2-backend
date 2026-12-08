//! A votação de um override (`goa2/server/overrides.py`): uma proposta por vez, votam os jogadores
//! **conectados** quando ela é aberta, passa com mais da metade, vence em 120 s. É coordenação, não
//! estado de jogo: não se grava, não aparece na visão e some num reinício. Só o resultado entra no
//! log (`ov_rewind`).
//!
//! Existem as cinco famílias: `rewind` (F5), `pause` (F6, o consenso que congela o relógio) e as da
//! F7: `patch` e `unstick` (as 19 operações do motor, `goa2::engine::overrides`) e `reveal_player`
//! (a mesa entrega o link de um lugar; não muda a partida).

use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

/// `FAMILIES`.
pub const FAMILIES: [&str; 5] = ["patch", "unstick", "rewind", "pause", "reveal_player"];

/// O que muda de uma proposta para outra: a família e o que ela leva.
#[derive(Clone, Debug)]
pub struct Draft {
    pub family: &'static str,
    /// A operação (`patch` e `unstick`).
    pub op: Option<String>,
    /// Os argumentos **como o cliente os mandou** (`patch`, `unstick`) ou `{"hero_id"}`
    /// (`reveal_player`); um objeto vazio nas outras.
    pub args: Value,
    pub to: Option<usize>,
    pub summary: String,
}

/// Uma proposta aberta, de qualquer das cinco famílias.
#[derive(Clone, Debug)]
pub struct Proposal {
    /// 12 dígitos hexadecimais (`uuid4().hex[:12]`).
    pub id: String,
    pub proposer: String,
    /// `"patch"`, `"unstick"`, `"rewind"`, `"pause"` ou `"reveal_player"`.
    pub family: &'static str,
    pub op: Option<String>,
    pub args: Value,
    /// Posição (no log) antes da qual a partida volta; só o rewind tem.
    pub to: Option<usize>,
    pub summary: String,
    /// Os jogadores conectados no momento da proposta, em ordem.
    pub eligible: Vec<String>,
    /// `hero_id → voto`.
    pub votes: Vec<(String, bool)>,
    /// `time.time() + prazo`, para a mensagem.
    pub expires_at: f64,
    /// O mesmo prazo no relógio do processo, para a tarefa da partida acordar.
    pub deadline: Instant,
}

impl Proposal {
    /// A proposta nova, com o voto "sim" do proponente.
    pub fn open(
        id: String,
        proposer: String,
        draft: Draft,
        eligible: Vec<String>,
        now: f64,
        timeout: Duration,
    ) -> Proposal {
        Proposal {
            id,
            family: draft.family,
            op: draft.op,
            args: draft.args,
            summary: draft.summary,
            votes: vec![(proposer.clone(), true)],
            proposer,
            to: draft.to,
            eligible,
            expires_at: now + timeout.as_secs_f64(),
            deadline: Instant::now() + timeout,
        }
    }

    /// A proposta de rewind nova.
    pub fn new(
        id: String,
        proposer: String,
        to: usize,
        eligible: Vec<String>,
        now: f64,
        timeout: Duration,
    ) -> Proposal {
        let draft = Draft {
            family: "rewind",
            op: None,
            args: json!({}),
            to: Some(to),
            summary: format!("Rewind the game to decision {to}"),
        };
        Proposal::open(id, proposer, draft, eligible, now, timeout)
    }

    /// A proposta de pausa (`family: "pause"`): sem `to`, sem `op`, sem `args`.
    pub fn pause(
        id: String,
        proposer: String,
        eligible: Vec<String>,
        now: f64,
        timeout: Duration,
    ) -> Proposal {
        let draft = Draft {
            family: "pause",
            op: None,
            args: json!({}),
            to: None,
            summary: "Pause the match".to_string(),
        };
        Proposal::open(id, proposer, draft, eligible, now, timeout)
    }

    /// Mais da metade dos eleitores.
    pub fn threshold(&self) -> usize {
        self.eligible.len() / 2 + 1
    }

    fn yes(&self) -> usize {
        self.votes.iter().filter(|(_, v)| *v).count()
    }

    /// `{"yes": [...], "no": [...]}`, cada lista em ordem alfabética.
    pub fn tally(&self) -> Value {
        let side = |want: bool| {
            let mut ids: Vec<&str> = self
                .votes
                .iter()
                .filter(|(_, v)| *v == want)
                .map(|(h, _)| h.as_str())
                .collect();
            ids.sort_unstable();
            ids
        };
        json!({"yes": side(true), "no": side(false)})
    }

    /// Quem votou "sim", em ordem alfabética (o `voters` do log).
    pub fn voters(&self) -> Vec<&str> {
        let mut ids: Vec<&str> = self
            .votes
            .iter()
            .filter(|(_, v)| *v)
            .map(|(h, _)| h.as_str())
            .collect();
        ids.sort_unstable();
        ids
    }

    /// `"applied"` ou `"rejected"` quando já se decidiu, `None` enquanto está aberta.
    pub fn outcome(&self) -> Option<&'static str> {
        let yes = self.yes();
        let no = self.votes.len() - yes;
        if yes >= self.threshold() {
            return Some("applied");
        }
        if yes + (self.eligible.len() - yes - no) < self.threshold() {
            return Some("rejected");
        }
        None
    }

    /// `register_vote`: só vota quem estava conectado na proposta; votar de novo troca o voto.
    pub fn vote(&mut self, hero: &str, approve: bool) -> Result<(), &'static str> {
        if !self.eligible.iter().any(|h| h == hero) {
            return Err("Only players connected at proposal time may vote");
        }
        match self.votes.iter_mut().find(|(h, _)| h == hero) {
            Some(slot) => slot.1 = approve,
            None => self.votes.push((hero.to_string(), approve)),
        }
        Ok(())
    }

    /// `OVERRIDE_PROPOSED`.
    pub fn proposed_msg(&self) -> Value {
        json!({
            "type": "OVERRIDE_PROPOSED",
            "proposal_id": self.id,
            "proposer_hero_id": self.proposer,
            "family": self.family,
            "op": self.op,
            "args": self.args,
            "to": self.to,
            "summary": self.summary,
            "eligible_voters": self.eligible,
            "threshold": self.threshold(),
            "tally": self.tally(),
            "expires_at": self.expires_at,
        })
    }

    /// `OVERRIDE_UPDATED`.
    pub fn updated_msg(&self) -> Value {
        json!({"type": "OVERRIDE_UPDATED", "proposal_id": self.id, "tally": self.tally()})
    }

    /// `OVERRIDE_RESOLVED`: `outcome` é `applied`, `rejected`, `expired` ou `cancelled`; `reason`
    /// (`{code, message}`) só quando a recusa tem causa.
    pub fn resolved_msg(&self, outcome: &str, reason: Option<Value>) -> Value {
        let mut m = Map::new();
        m.insert("type".into(), json!("OVERRIDE_RESOLVED"));
        m.insert("proposal_id".into(), json!(self.id));
        m.insert("outcome".into(), json!(outcome));
        m.insert("tally".into(), self.tally());
        if let Some(reason) = reason {
            m.insert("reason".into(), reason);
        }
        Value::Object(m)
    }
}

/// `bool(x)` do Python para o `approve` do voto.
pub fn py_truthy(value: Option<&Value>) -> bool {
    match value {
        None | Some(Value::Null) | Some(Value::Bool(false)) => false,
        Some(Value::Bool(true)) => true,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

/// O `to` de um `PROPOSE_OVERRIDE` de rewind: um inteiro não negativo (`true` e `5.0` não valem,
/// como `isinstance(x, int)` e `isinstance(x, bool)` no Python).
pub fn rewind_target(data: &Map<String, Value>) -> Option<usize> {
    match data.get("to")? {
        Value::Number(n) => n.as_u64().and_then(|v| usize::try_from(v).ok()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn proposal(voters: &[&str]) -> Proposal {
        Proposal::new(
            "abc".into(),
            voters[0].into(),
            7,
            voters.iter().map(|v| v.to_string()).collect(),
            100.0,
            Duration::from_secs(120),
        )
    }

    #[test]
    fn it_passes_with_more_than_half_and_fails_when_the_majority_is_out_of_reach() {
        // Um só jogador: o "sim" do proponente basta.
        assert_eq!(proposal(&["a"]).outcome(), Some("applied"));
        // Dois: precisa dos dois; um "não" derruba de imediato.
        let mut two = proposal(&["a", "b"]);
        assert_eq!(two.threshold(), 2);
        assert_eq!(two.outcome(), None);
        two.vote("b", false).unwrap();
        assert_eq!(two.outcome(), Some("rejected"));
        two.vote("b", true).unwrap();
        assert_eq!(two.outcome(), Some("applied"));
        // Quatro: três votos "sim"; dois "não" já decidem.
        let mut four = proposal(&["a", "b", "c", "d"]);
        assert_eq!(four.threshold(), 3);
        four.vote("b", false).unwrap();
        assert_eq!(four.outcome(), None);
        four.vote("c", false).unwrap();
        assert_eq!(four.outcome(), Some("rejected"));
        assert_eq!(
            four.vote("z", true),
            Err("Only players connected at proposal time may vote")
        );
    }

    #[test]
    fn the_messages_have_the_python_keys_in_order() {
        let p = proposal(&["hero_a", "hero_b"]);
        let keys: Vec<String> = p
            .proposed_msg()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            keys,
            [
                "type",
                "proposal_id",
                "proposer_hero_id",
                "family",
                "op",
                "args",
                "to",
                "summary",
                "eligible_voters",
                "threshold",
                "tally",
                "expires_at"
            ]
        );
        assert_eq!(p.proposed_msg()["summary"], "Rewind the game to decision 7");
        assert_eq!(
            p.proposed_msg()["tally"],
            json!({"yes": ["hero_a"], "no": []})
        );
        assert_eq!(p.proposed_msg()["expires_at"], 220.0);
        assert!(p.resolved_msg("expired", None).get("reason").is_none());
        let reason = json!({"code": "no_replay", "message": "m"});
        assert_eq!(
            p.resolved_msg("rejected", Some(reason.clone()))["reason"],
            reason
        );
    }

    #[test]
    fn target_and_truthiness_follow_python() {
        let obj = |v: Value| v.as_object().unwrap().clone();
        assert_eq!(rewind_target(&obj(json!({"to": 5}))), Some(5));
        assert_eq!(rewind_target(&obj(json!({"to": 0}))), Some(0));
        for bad in [
            json!({"to": -1}),
            json!({"to": 5.0}),
            json!({"to": true}),
            json!({"to": "5"}),
            json!({}),
        ] {
            assert_eq!(rewind_target(&obj(bad.clone())), None, "{bad}");
        }
        assert!(
            py_truthy(Some(&json!(true)))
                && py_truthy(Some(&json!(1)))
                && py_truthy(Some(&json!("no")))
        );
        assert!(
            !py_truthy(None)
                && !py_truthy(Some(&json!(0)))
                && !py_truthy(Some(&json!("")))
                && !py_truthy(Some(&json!(null)))
        );
    }
}
