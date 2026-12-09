//! The decision and the value for the network: the legal candidates and the move head's context
//! (Python's `encode_decision`) and the value head's stable-boundary context
//! (`encode_stable_value`).
//!
//! The translator builds the graph of the decider's view (`translate.rs`) and then the candidates, in the
//! engine's order: in planning, the cards of the hand (and the two-card hero's "I'm done"); in a
//! request, the options (minus an explicit "SKIP" when the request already allows skipping) and the "SKIP" at the end.

use super::boundary::{Boundary, BoundaryKind};
use super::direct::{Direct, build_value_graph};
use super::hash::Scratch;
use super::kinds::Kinds;
use super::map::MapCache;
use super::plan::{MAX_SLOTS, Plan, Sink, TranslateError, V, blank, fail, slots};
use super::schema::{Record, SchemaError, Schemas};
use super::translate::{Ctx, GraphPlans, Lookup, Snap, Translated, build_graph};
use goa2::data::Action;
use goa2::domain::state::{Game, State};
use goa2::domain::wire::{Meta, V as WireV, option_id};
use goa2::engine::context::{Key, Val};
use goa2::engine::end_phase::upgrade_options;
use goa2::engine::phases::planning_open_for_second_card;
use goa2::engine::{Choice, ReqKind, Request, Sel};

/// The candidate types.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CandKind {
    Finish,
    Skip,
    Card,
    Unit,
    Hex,
    Number,
    Option,
    Action,
    Entity,
}

impl CandKind {
    pub const COUNT: usize = 9;
    pub const ALL: [CandKind; Self::COUNT] = [
        CandKind::Finish,
        CandKind::Skip,
        CandKind::Card,
        CandKind::Unit,
        CandKind::Hex,
        CandKind::Number,
        CandKind::Option,
        CandKind::Action,
        CandKind::Entity,
    ];

    pub fn name(self) -> &'static str {
        match self {
            CandKind::Finish => "FINISH",
            CandKind::Skip => "SKIP",
            CandKind::Card => "CARD",
            CandKind::Unit => "UNIT",
            CandKind::Hex => "HEX",
            CandKind::Number => "NUMBER",
            CandKind::Option => "OPTION",
            CandKind::Action => "ACTION",
            CandKind::Entity => "ENTITY",
        }
    }

    pub fn from_name(name: &str) -> Option<CandKind> {
        Self::ALL.into_iter().find(|k| k.name() == name)
    }

    fn names(self) -> &'static [&'static str] {
        match self {
            CandKind::Finish | CandKind::Skip | CandKind::Unit | CandKind::Entity => {
                CandSimple::NAMES
            }
            CandKind::Card => CandCard::NAMES,
            CandKind::Hex => CandHex::NAMES,
            CandKind::Number => CandNumber::NAMES,
            CandKind::Option => CandOption::NAMES,
            CandKind::Action => CandAction::NAMES,
        }
    }
}

slots!(CandSimple[TargetRef = "target_ref"]);
slots!(CandCard [
    OptionDefenseValue = "option_defense_value", OptionBaseDefense = "option_base_defense",
    TargetRef = "target_ref",
]);
slots!(CandHex [Q = "q", R = "r", S = "s", TargetRef = "target_ref"]);
slots!(CandNumber [Value = "value", TargetRef = "target_ref"]);
slots!(CandOption [OptionId = "option_id", TargetRef = "target_ref"]);
slots!(CandAction [
    OptionValue = "option_value", ActionId = "action_id", TargetRef = "target_ref",
]);
slots!(DecisionCtx [
    DecisionKind = "decision_kind", InputRequestType = "input_request_type",
    CanSkip = "can_skip", SemanticRole = "semantic_role", AttackValue = "attack_value",
    DefenseNeeded = "defense_needed", MinionModifier = "minion_modifier",
]);
slots!(ValueCtx[BoundaryKind = "boundary_kind"]);

/// The context plan (one row) of one of the heads.
pub(super) struct ContextPlan {
    pub(super) record: Record,
    pub(super) plan: Plan,
}

impl ContextPlan {
    fn new(record: &Record, names: &[&str]) -> Result<ContextPlan, SchemaError> {
        Ok(ContextPlan {
            plan: Plan::new(record, names)?,
            record: record.clone(),
        })
    }
}

/// What decides: a decision's request, or the planning, or a hero's upgrade.
#[derive(Copy, Clone, Debug)]
pub enum Decision<'a> {
    /// A hero's card (or the "I'm done", if `can_finish`) in planning.
    Planning { hero: u8 },
    /// An open request, answered by `owner`.
    Input { owner: u8, request: &'a Request },
    /// The card that `hero` takes into the hand: a card request with the pairs offered.
    Upgrade { hero: u8 },
}

/// Who translates.
pub struct Translator {
    pub(super) graphs: [GraphPlans; 2],
    candidates: Kinds<CandKind>,
    candidate_index: [u8; CandKind::COUNT],
    max_numeric: usize,
    max_categorical: usize,
    max_refs: usize,
    pub(super) decision_ctx: ContextPlan,
    pub(super) value_ctx: ContextPlan,
    maps: Vec<MapCache>,
    scratch: Scratch,
    tmp: Vec<f32>,
    direct: Direct,
    digests: (String, String),
}

/// The head that the position feeds.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Head {
    Policy = 0,
    Value = 1,
}

/// Stored maps (each map in the game is one; there are no more than that in the game).
const MAX_MAPS: usize = 8;

impl Translator {
    pub fn new(schemas: &Schemas) -> Result<Translator, SchemaError> {
        let candidates = Kinds::new(
            &schemas.decision.candidates,
            "candidate",
            CandKind::from_name,
            CandKind::COUNT,
            |k| (k.names(), k as usize),
        )?;
        let mut candidate_index = [0u8; CandKind::COUNT];
        for (i, k) in candidates.kinds.iter().enumerate() {
            candidate_index[*k as usize] = i as u8;
        }
        let max_numeric = candidates
            .plans
            .iter()
            .map(|p| p.numeric_width)
            .max()
            .unwrap_or(0);
        let max_categorical = candidates
            .plans
            .iter()
            .map(Plan::categorical_width)
            .max()
            .unwrap_or(0);
        let max_refs = candidates
            .plans
            .iter()
            .map(Plan::reference_width)
            .max()
            .unwrap_or(0);
        Ok(Translator {
            graphs: [
                GraphPlans::new(&schemas.decision.tokens, &schemas.decision.relationships)?,
                GraphPlans::new(&schemas.value.tokens, &schemas.value.relationships)?,
            ],
            candidates,
            candidate_index,
            max_numeric,
            max_categorical,
            max_refs,
            decision_ctx: ContextPlan::new(&schemas.decision.context, DecisionCtx::NAMES)?,
            value_ctx: ContextPlan::new(&schemas.value.context, ValueCtx::NAMES)?,
            maps: Vec::new(),
            scratch: Scratch::default(),
            tmp: Vec::new(),
            direct: Direct::default(),
            digests: (
                schemas.decision.digest.clone(),
                schemas.value.digest.clone(),
            ),
        })
    }

    /// The digests of the two schemas (policy and value).
    pub fn schema_digests(&self) -> (&str, &str) {
        (&self.digests.0, &self.digests.1)
    }

    /// An empty position in the format of the head's schema.
    pub fn blank(&self, head: Head) -> Translated {
        let g = &self.graphs[head as usize];
        Translated::new(g.tokens.kinds.len(), g.edges.kinds.len())
    }

    /// The names of the piece, edge and candidate types, in the schema's order (to build the `.npz`
    /// keys).
    pub fn names(&self, head: Head) -> Names<'_> {
        let g = &self.graphs[head as usize];
        Names {
            tokens: g.tokens.records.iter().map(|r| r.kind.as_str()).collect(),
            edges: g.edges.records.iter().map(|r| r.kind.as_str()).collect(),
            candidates: self
                .candidates
                .records
                .iter()
                .map(|r| r.kind.as_str())
                .collect(),
            token_plans: g.tokens.plans.iter().collect(),
            edge_plans: g.edges.plans.iter().collect(),
        }
    }

    pub fn candidate_widths(&self) -> (usize, usize, usize) {
        (self.max_numeric, self.max_categorical, self.max_refs)
    }

    pub fn context_widths(&self, head: Head) -> (usize, usize) {
        let c = match head {
            Head::Policy => &self.decision_ctx,
            Head::Value => &self.value_ctx,
        };
        (c.plan.numeric_width, c.plan.categorical_width())
    }

    fn map_index(&mut self, game: &Game, head: Head) -> Result<usize, TranslateError> {
        let h = head as usize;
        if let Some(i) = self.maps.iter().position(|m| m.matches(&game.board, h)) {
            return Ok(i);
        }
        if self.maps.len() >= MAX_MAPS {
            self.maps.remove(0);
        }
        let built = MapCache::build(
            &game.board,
            &mut self.graphs[h],
            h,
            &mut self.scratch,
            &mut self.tmp,
        )?;
        self.maps.push(built);
        Ok(self.maps.len() - 1)
    }

    /// The position for the move head: `owner`'s view, the graph and the candidates of `decision`.
    pub fn policy(
        &mut self,
        game: &Game,
        st: &State,
        decision: Decision<'_>,
        out: &mut Translated,
    ) -> Result<(), TranslateError> {
        let owner = match decision {
            Decision::Planning { hero } | Decision::Upgrade { hero } => hero,
            Decision::Input { owner, .. } => owner,
        };
        let hero_id = game.heroes[owner as usize].id.as_str();
        out.clear();
        let snap = Snap::new(game, st, owner);
        let acting = st
            .acting_piece()
            .map(|e| game.entity_py_id(&st.entities[e as usize]));
        let cx = Ctx {
            game,
            st,
            snap: &snap,
            perspective: game.heroes[owner as usize].team.name(),
            private_hero: hero_id,
            resolution_owner: Some(hero_id),
            acting_piece: acting.as_deref(),
        };
        let m = self.map_index(game, Head::Policy)?;
        let lookup = build_graph(
            &mut self.graphs[0],
            &self.maps[m],
            &mut self.scratch,
            &mut self.tmp,
            &cx,
            out,
        )?;
        let map = &self.maps[m];
        let mut builder = Candidates {
            translator: CandidateParts {
                kinds: &mut self.candidates,
                index: self.candidate_index,
                max: (self.max_numeric, self.max_categorical, self.max_refs),
                scratch: &mut self.scratch,
                tmp: &mut self.tmp,
            },
            game,
            st,
            map,
            lookup: &lookup,
            owner,
            hero_ref: lookup
                .heroes
                .get(hero_id)
                .copied()
                .map(|r| (lookup.hero_kind, r)),
            out,
        };
        let ctx = match decision {
            Decision::Planning { .. } => {
                let can_finish = planning_open_for_second_card(game, st, owner);
                builder.planning(can_finish)?;
                DecisionContext {
                    kind: "CARD",
                    request_type: None,
                    can_skip: false,
                    role: "PLANNING",
                    request: None,
                }
            }
            Decision::Input { request, .. } => {
                builder.input(request)?;
                DecisionContext {
                    kind: "INPUT",
                    request_type: Some(request.kind.name()),
                    can_skip: request.can_skip,
                    role: semantic_role(st, request.kind),
                    request: Some(request),
                }
            }
            Decision::Upgrade { hero } => {
                builder.upgrade(hero)?;
                DecisionContext {
                    kind: "INPUT",
                    request_type: Some(ReqKind::UpgradePhase.name()),
                    can_skip: false,
                    role: "UPGRADE_CHOICE",
                    request: None,
                }
            }
        };
        let mut v = blank();
        v[DecisionCtx::DecisionKind as usize] = V::Str(ctx.kind);
        v[DecisionCtx::InputRequestType as usize] = ctx.request_type.map_or(V::Missing, V::Str);
        v[DecisionCtx::CanSkip as usize] = V::Bool(ctx.can_skip);
        v[DecisionCtx::SemanticRole as usize] = V::Str(ctx.role);
        if let Some(r) = ctx.request {
            for (key, slot) in [
                ("attack_value", DecisionCtx::AttackValue),
                ("defense_needed", DecisionCtx::DefenseNeeded),
                ("minion_modifier", DecisionCtx::MinionModifier),
            ] {
                if let Some(n) = request_number(r, key) {
                    v[slot as usize] = V::Int(n);
                }
            }
        }
        push_context(
            &mut self.decision_ctx,
            &v,
            &mut self.scratch,
            &mut self.tmp,
            out,
        )
    }

    /// The bytes the translator holds between calls, apart from the plans: the value graph's scratch
    /// (the direct read), the hash's and the columns', and the stored maps.
    pub fn scratch_bytes(&self) -> usize {
        self.direct.bytes() + self.tmp.capacity() * std::mem::size_of::<f32>()
    }

    /// The position for the value head at a stable boundary, seen by `viewer`: the graph read
    /// directly from the `State` (`direct.rs`), without building the JSON view. It is what the leaf uses.
    pub fn value(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
        out: &mut Translated,
    ) -> Result<(), TranslateError> {
        out.clear();
        let m = self.map_index(game, Head::Value)?;
        build_value_graph(
            &mut self.direct,
            &mut self.graphs[1],
            &self.maps[m],
            &mut self.scratch,
            &mut self.tmp,
            game,
            st,
            viewer,
            boundary.actor,
            out,
        )?;
        self.push_value_context(boundary, out)
    }

    fn push_value_context(
        &mut self,
        boundary: &Boundary,
        out: &mut Translated,
    ) -> Result<(), TranslateError> {
        let mut v = blank();
        v[ValueCtx::BoundaryKind as usize] = V::Str(match boundary.kind {
            BoundaryKind::ActorReady => "ACTOR_READY",
            BoundaryKind::PlanningReady => "PLANNING_READY",
        });
        push_context(
            &mut self.value_ctx,
            &v,
            &mut self.scratch,
            &mut self.tmp,
            out,
        )
    }

    /// `value` through the JSON view path (`Snap` + `build_graph`): the reference that the check
    /// compares with the direct read, and what the benchmark measures as "before".
    pub fn value_json(
        &mut self,
        game: &Game,
        st: &State,
        boundary: &Boundary,
        viewer: u8,
        out: &mut Translated,
    ) -> Result<(), TranslateError> {
        let hero_id = game.heroes[viewer as usize].id.as_str();
        out.clear();
        let mut snap = Snap::new(game, st, viewer);
        let actor = boundary.actor.map(|h| game.heroes[h as usize].id.as_str());
        // The boundary, and not the historical actor that the engine leaves, rules the graph's context.
        snap.head.insert(
            "current_actor_id".into(),
            actor.map_or(serde_json::Value::Null, serde_json::Value::from),
        );
        let acting = if actor.is_some() {
            st.acting_piece()
                .map(|e| game.entity_py_id(&st.entities[e as usize]))
        } else {
            None
        };
        let cx = Ctx {
            game,
            st,
            snap: &snap,
            perspective: game.heroes[viewer as usize].team.name(),
            private_hero: hero_id,
            resolution_owner: actor,
            acting_piece: acting.as_deref(),
        };
        let m = self.map_index(game, Head::Value)?;
        build_graph(
            &mut self.graphs[1],
            &self.maps[m],
            &mut self.scratch,
            &mut self.tmp,
            &cx,
            out,
        )?;
        self.push_value_context(boundary, out)
    }
}

/// The names and plans of a head, for whoever builds the `.npz` keys.
pub struct Names<'a> {
    pub tokens: Vec<&'a str>,
    pub edges: Vec<&'a str>,
    pub candidates: Vec<&'a str>,
    pub token_plans: Vec<&'a Plan>,
    pub edge_plans: Vec<&'a Plan>,
}

struct DecisionContext<'r> {
    kind: &'static str,
    request_type: Option<&'static str>,
    can_skip: bool,
    role: &'static str,
    request: Option<&'r Request>,
}

fn push_context(
    plan: &mut ContextPlan,
    values: &[V<'_>; MAX_SLOTS],
    scratch: &mut Scratch,
    tmp: &mut Vec<f32>,
    out: &mut Translated,
) -> Result<(), TranslateError> {
    let table = &mut out.position.context;
    let refs = &mut out.context_refs;
    let mut sink = Sink {
        numeric: &mut table.numeric,
        valid: &mut table.valid,
        categorical: &mut table.categorical,
        ref_index: &mut refs.index,
        ref_kind: &mut refs.kind,
    };
    plan.plan
        .push(&plan.record, values, &mut [], scratch, tmp, &mut sink)?;
    table.rows += 1;
    Ok(())
}

/// Python's `request_numbers`: the number of `request.context[key]`, if it is an integer (or decimal).
fn request_number(request: &Request, key: &str) -> Option<i64> {
    request
        .context
        .iter()
        .find_map(|(k, v)| match (*k == key, v) {
            (true, Meta::V(WireV::Int(n) | WireV::Signed(n))) => Some(i64::from(*n)),
            _ => None,
        })
}

/// `classify_decision`: the request's role for the network.
fn semantic_role(st: &State, kind: ReqKind) -> &'static str {
    match kind {
        ReqKind::ChooseAction => "ACTION_CHOICE",
        ReqKind::ChooseActor => "ACTOR_CHOICE",
        ReqKind::SelectUnit => {
            if matches!(
                st.ctx.some(Key::CurrentActionType),
                Some(Val::Action(Action::Attack))
            ) {
                "ATTACK_TARGET"
            } else {
                "UNIT_SELECTION"
            }
        }
        ReqKind::SelectUnitOrToken => "UNIT_SELECTION",
        ReqKind::SelectHex => "SPATIAL_SELECTION",
        ReqKind::SelectCard => "CARD_SELECTION",
        ReqKind::SelectCardOrPass => "DEFENSE_REACTION",
        ReqKind::SelectNumber => "NUMBER_SELECTION",
        ReqKind::SelectOption => "OPTION_SELECTION",
        ReqKind::ConfirmPassive => "PASSIVE_REACTION",
        ReqKind::ChooseRespawn => "RESPAWN_CHOICE",
        ReqKind::ChooseRespawnHex => "RESPAWN_DESTINATION",
        ReqKind::UpgradePhase => "UPGRADE_CHOICE",
    }
}

struct CandidateParts<'t> {
    kinds: &'t mut Kinds<CandKind>,
    index: [u8; CandKind::COUNT],
    max: (usize, usize, usize),
    scratch: &'t mut Scratch,
    tmp: &'t mut Vec<f32>,
}

struct Candidates<'t, 'a> {
    translator: CandidateParts<'t>,
    game: &'a Game,
    st: &'a State,
    map: &'a MapCache,
    lookup: &'a Lookup<'a>,
    owner: u8,
    hero_ref: Option<(u8, u32)>,
    out: &'t mut Translated,
}

impl Candidates<'_, '_> {
    /// Adds a candidate: `values` with the target in the slot of `target_ref`.
    fn push(&mut self, kind: CandKind, values: &[V<'_>; MAX_SLOTS]) -> Result<(), TranslateError> {
        let t = &mut self.translator;
        let k = t.index[kind as usize] as usize;
        let table = &mut self.out.position.candidates.table;
        let refs = &mut self.out.candidate_refs;
        let (n0, c0, r0) = (
            table.numeric.len(),
            table.categorical.len(),
            refs.index.len(),
        );
        let mut sink = Sink {
            numeric: &mut table.numeric,
            valid: &mut table.valid,
            categorical: &mut table.categorical,
            ref_index: &mut refs.index,
            ref_kind: &mut refs.kind,
        };
        t.kinds.push(k, values, t.scratch, t.tmp, &mut sink)?;
        // The target is the candidate's first reference (column 0), if any.
        let first = (refs.index.len() > r0 && refs.index[r0] >= 0)
            .then(|| (refs.kind[r0] as u8, refs.index[r0] as u32));
        // Completes the row up to the width of the largest type: zero and invalid, -1 in the references.
        let (wn, wc, wr) = t.max;
        table.numeric.resize(n0 + wn, 0.0);
        table.valid.resize(n0 + wn, false);
        table.categorical.resize(c0 + wc, 0);
        refs.index.resize(r0 + wr, -1);
        refs.kind.resize(r0 + wr, -1);
        table.rows += 1;
        let c = &mut self.out.position.candidates;
        c.kind.push(k as u8);
        c.target.push(first);
        Ok(())
    }

    fn target_of(&self, card_id: &str) -> Option<(u8, u32)> {
        self.lookup.cards.get(card_id).copied()
    }

    fn planning(&mut self, can_finish: bool) -> Result<(), TranslateError> {
        let hand: Vec<&str> = self.st.heroes[self.owner as usize]
            .hand
            .iter()
            .map(|&c| self.game.cards[c as usize].id.as_str())
            .collect();
        for id in hand {
            // A card that does not appear in the graph (hidden hand) goes to the first card of the hand of
            // whoever decides, or to the hero themselves if there is not even that.
            let target = self.target_of(id).or_else(|| {
                self.lookup
                    .owner_hand
                    .map(|r| (self.lookup.card_kind, r))
                    .or(self.hero_ref)
            });
            let mut v = blank();
            v[CandCard::TargetRef as usize] = target.map_or(V::Missing, |(k, r)| V::Ref(k, r));
            self.push(CandKind::Card, &v)?;
        }
        if can_finish {
            self.push(CandKind::Finish, &blank())?;
        }
        Ok(())
    }

    fn upgrade(&mut self, hero: u8) -> Result<(), TranslateError> {
        for pair in upgrade_options(self.game, self.st, hero) {
            for card in pair {
                let id = self.game.cards[card as usize].id.as_str();
                let Some(target) = self.target_of(id) else {
                    return fail(format!("upgrade card {id} with no piece in the graph"));
                };
                let mut v = blank();
                v[CandCard::TargetRef as usize] = V::Ref(target.0, target.1);
                self.push(CandKind::Card, &v)?;
            }
        }
        Ok(())
    }

    /// Hero `owner` has the card `id` (deck, spells or ultimate): `get_card_for_hero`.
    fn owns_card(&self, id: &str) -> bool {
        self.game
            .card_by_id(id)
            .is_some_and(|c| self.game.card_owner(c) == Some(self.owner))
    }

    fn input(&mut self, request: &Request) -> Result<(), TranslateError> {
        if !self.st.numbers() {
            return fail(
                "the engine has no numbers (Events::numbers_only): each option's are missing",
            );
        }
        let game = self.game;
        let st = self.st;
        for (i, sel) in request.options.iter().enumerate() {
            // `_branch_options`: the explicit "SKIP" next to `can_skip` is the same as the closing "SKIP".
            if request.can_skip && matches!(sel, Sel::Choice(Choice::Skip)) {
                continue;
            }
            let info = request.option_info.get(i);
            let number = |key: &str| {
                info.and_then(|inf| {
                    inf.metadata
                        .iter()
                        .flatten()
                        .find_map(|(k, v)| match (*k == key, v) {
                            (true, WireV::Int(n) | WireV::Signed(n)) => Some(V::Int(i64::from(*n))),
                            _ => None,
                        })
                })
                .unwrap_or(V::Missing)
            };
            let mut v = blank();
            match request.kind {
                ReqKind::SelectCard | ReqKind::SelectCardOrPass | ReqKind::UpgradePhase => {
                    let id = option_id(game, st, sel);
                    let revealed = info.is_some_and(|inf| {
                        inf.metadata.iter().flatten().any(|(k, v)| {
                            *k == "revealed_to_chooser" && matches!(v, WireV::Bool(true))
                        })
                    });
                    let target = match self.target_of(&id) {
                        Some(t) => t,
                        None if revealed
                            || self.owns_card(&id)
                            || (request.kind == ReqKind::SelectCardOrPass && id == "PASS") =>
                        {
                            let Some(t) = self.hero_ref else {
                                return fail("the deciding hero has no piece in the graph");
                            };
                            t
                        }
                        None => {
                            return fail(format!("hidden card {id} with no piece in the graph"));
                        }
                    };
                    v[CandCard::OptionDefenseValue as usize] = number("defense_value");
                    v[CandCard::OptionBaseDefense as usize] = number("base_defense");
                    v[CandCard::TargetRef as usize] = V::Ref(target.0, target.1);
                    self.push(CandKind::Card, &v)?;
                }
                ReqKind::SelectUnit | ReqKind::ChooseActor | ReqKind::SelectUnitOrToken => {
                    let id = option_id(game, st, sel);
                    if let Some(&(k, r)) = self.lookup.units.get(id.as_str()) {
                        v[CandSimple::TargetRef as usize] = V::Ref(k, r);
                        self.push(CandKind::Unit, &v)?;
                    } else if let Some(&(k, r)) = self.lookup.entities.get(id.as_str()) {
                        v[CandSimple::TargetRef as usize] = V::Ref(k, r);
                        self.push(CandKind::Entity, &v)?;
                    } else {
                        return fail(format!("unit {id} with no piece in the graph"));
                    }
                }
                ReqKind::SelectHex | ReqKind::ChooseRespawnHex => {
                    let Sel::Hex(h) = sel else {
                        return fail("tile candidate without a coordinate");
                    };
                    let Some((_, row)) = self.map.tile_at(&game.board, *h) else {
                        return fail(format!("tile {h} with no piece in the graph"));
                    };
                    v[CandHex::Q as usize] = V::Int(i64::from(h.q));
                    v[CandHex::R as usize] = V::Int(i64::from(h.r));
                    v[CandHex::S as usize] = V::Int(i64::from(h.s()));
                    v[CandHex::TargetRef as usize] = V::Ref(self.lookup.tile_kind, row);
                    self.push(CandKind::Hex, &v)?;
                }
                ReqKind::SelectNumber => {
                    let Sel::Int(n) = sel else {
                        return fail("number candidate without a number");
                    };
                    v[CandNumber::Value as usize] = V::Int(*n);
                    self.push(CandKind::Number, &v)?;
                }
                ReqKind::ChooseAction | ReqKind::ChooseRespawn => {
                    let id = option_id(game, st, sel);
                    v[CandAction::OptionValue as usize] = number("value");
                    v[CandAction::ActionId as usize] = V::Str(&id);
                    self.push(CandKind::Action, &v)?;
                }
                ReqKind::SelectOption | ReqKind::ConfirmPassive => {
                    let id = option_id(game, st, sel);
                    v[CandOption::OptionId as usize] = V::Str(&id);
                    self.push(CandKind::Option, &v)?;
                }
            }
        }
        if request.can_skip {
            self.push(CandKind::Skip, &blank())?;
        }
        Ok(())
    }
}
