//! The vote on an override (`goa2/server/overrides.py`): one proposal at a time, the players
//! **connected** when it is opened vote, it passes with more than half, expires in 120 s. It is coordination, not
//! game state: it is not saved, does not appear in the view and vanishes on a restart. Only the result enters the
//! log (`ov_rewind`).
//!
//! All five families exist: `rewind` (F5), `pause` (F6, the consensus that freezes the clock) and those of
//! F7: `patch` and `unstick` (the engine's 19 operations, `goa2::engine::overrides`) and `reveal_player`
//! (the table delivers a seat's link; does not change the game).

use serde_json::{Map, Value, json};
use std::time::{Duration, Instant};

/// `FAMILIES`.
pub const FAMILIES: [&str; 5] = ["patch", "unstick", "rewind", "pause", "reveal_player"];

/// What changes from one proposal to another: the family and what it carries.
#[derive(Clone, Debug)]
pub struct Draft {
    pub family: &'static str,
    /// The operation (`patch` and `unstick`).
    pub op: Option<String>,
    /// The arguments **as the client sent them** (`patch`, `unstick`) or `{"hero_id"}`
    /// (`reveal_player`); an empty object in the others.
    pub args: Value,
    pub to: Option<usize>,
    pub summary: String,
}

/// An open proposal, of any of the five families.
#[derive(Clone, Debug)]
pub struct Proposal {
    /// 12 hexadecimal digits (`uuid4().hex[:12]`).
    pub id: String,
    pub proposer: String,
    /// `"patch"`, `"unstick"`, `"rewind"`, `"pause"` or `"reveal_player"`.
    pub family: &'static str,
    pub op: Option<String>,
    pub args: Value,
    /// Position (in the log) before which the game goes back; only the rewind has it.
    pub to: Option<usize>,
    pub summary: String,
    /// The players connected at the time of the proposal, in order.
    pub eligible: Vec<String>,
    /// `hero_id -> vote`.
    pub votes: Vec<(String, bool)>,
    /// `time.time() + deadline`, for the message.
    pub expires_at: f64,
    /// The same deadline on the process clock, for the game task to wake.
    pub deadline: Instant,
}

impl Proposal {
    /// The new proposal, with the proposer's "yes" vote.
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

    /// The new rewind proposal.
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

    /// The pause proposal (`family: "pause"`): no `to`, no `op`, no `args`.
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

    /// More than half of the voters.
    pub fn threshold(&self) -> usize {
        self.eligible.len() / 2 + 1
    }

    fn yes(&self) -> usize {
        self.votes.iter().filter(|(_, v)| *v).count()
    }

    /// `{"yes": [...], "no": [...]}`, each list in alphabetical order.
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

    /// Whoever voted "yes", in alphabetical order (the log's `voters`).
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

    /// `"applied"` or `"rejected"` once decided, `None` while open.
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

    /// `register_vote`: only whoever was connected at the proposal votes; voting again changes the vote.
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

    /// `OVERRIDE_RESOLVED`: `outcome` is `applied`, `rejected`, `expired` or `cancelled`; `reason`
    /// (`{code, message}`) only when the refusal has a cause.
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

/// Python's `bool(x)` for the vote's `approve`.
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

/// The `to` of a rewind `PROPOSE_OVERRIDE`: a non-negative integer (`true` and `5.0` do not count,
/// like `isinstance(x, int)` and `isinstance(x, bool)` in Python).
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
        // One player: the proposer's "yes" is enough.
        assert_eq!(proposal(&["a"]).outcome(), Some("applied"));
        // Two: both are needed; a "no" defeats it immediately.
        let mut two = proposal(&["a", "b"]);
        assert_eq!(two.threshold(), 2);
        assert_eq!(two.outcome(), None);
        two.vote("b", false).unwrap();
        assert_eq!(two.outcome(), Some("rejected"));
        two.vote("b", true).unwrap();
        assert_eq!(two.outcome(), Some("applied"));
        // Four: three "yes" votes; two "no" already decide.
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
