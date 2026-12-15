//! The human yardstick (`human_benchmark`): what a bot would pick where a human picked.
//!
//! The league measures bots against bots. This measures them against humans: it reads recorded
//! games (the server's replay `.jsonl`, rules version 11), redoes each with the engine's replay
//! code, and at every decision a human made rebuilds the state just before it and asks the bots
//! what they would pick. The output is how often each bot picks what the human picked, by kind of
//! request, next to the chance level (what picking at random among the options would agree), and a
//! behaviour table with the human's row next to the bots' (the same columns as the league's).
//!
//! **Who is the human.** The log marks the decisions a bot made (`"automatic": true`, the same
//! flag the server puts on a decision it resolves by itself). A hero with an `input` record
//! without the flag is a human hero; all its decisions count: the cards it commits in planning, and
//! its inputs. A hero with no such record is a bot or has nothing to choose, and is not counted.
//!
//! **Which state.** The replayed state is the real one (the human saw only a view of it). A rule
//! of thumb reads the same state a live bot does. A search bot determinizes what the hero cannot
//! see, so it never reads hidden cards either.
//!
//! **Agreement.** A decision agrees when the bot picks exactly what the human did, except for a
//! tile: there the table has two rows, the exact tile and the same zone. `chance` is the mean of
//! 1 over the options of each decision (for the zone row, the share of the options in the human's
//! zone).
//!
//! **Memory.** One replay at a time (its records, its state and one agent per bot) and counters.

use crate::agent::{Agent, Answer, Ask, Plan};
use crate::behaviour::{Behaviour, Picked, Tracker, enemy_pick};
use crate::driver::Reason;
use crate::generate::league::{Bot, Entrant, Player, Setup, rate};
use goa2::data::HeroDef;
use goa2::domain::board::{Board, ZoneId};
use goa2::domain::state::{Game, Phase, State};
use goa2::engine::replay;
use goa2::engine::session::{GameOptions, selection_from_json};
use goa2::engine::{Choice, ReqKind, Request, Sel};
use serde_json::Value;
use std::fmt::Write;

/// The kinds of decision the report separates.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The card committed in planning.
    Plan,
    /// The action chosen on a card (`CHOOSE_ACTION`).
    Action,
    /// A unit or token picked (an attack's target, a push's...).
    Target,
    /// A tile picked: the same zone as the human's.
    Zone,
    /// A tile picked: the exact tile.
    Tile,
    /// A card picked inside an effect (a discard, a retrieval).
    Card,
    /// The card kept at the upgrade.
    Upgrade,
    /// Everything else (an option, a number, a confirmation, a respawn).
    Other,
}

impl Kind {
    pub const ALL: [Kind; 8] = [
        Kind::Plan,
        Kind::Action,
        Kind::Target,
        Kind::Zone,
        Kind::Tile,
        Kind::Card,
        Kind::Upgrade,
        Kind::Other,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Plan => "plan (card)",
            Kind::Action => "action",
            Kind::Target => "target",
            Kind::Zone => "hex (zone)",
            Kind::Tile => "hex (tile)",
            Kind::Card => "card (effect)",
            Kind::Upgrade => "upgrade",
            Kind::Other => "other",
        }
    }

    fn slot(self) -> usize {
        Kind::ALL
            .iter()
            .position(|k| *k == self)
            .unwrap_or_default()
    }

    /// The kind of an input request, and the second kind a tile request also counts for.
    fn of_request(kind: ReqKind) -> (Kind, Option<Kind>) {
        match kind {
            ReqKind::ChooseAction => (Kind::Action, None),
            ReqKind::SelectUnit | ReqKind::SelectUnitOrToken | ReqKind::ChooseActor => {
                (Kind::Target, None)
            }
            ReqKind::SelectHex | ReqKind::ChooseRespawnHex => (Kind::Zone, Some(Kind::Tile)),
            ReqKind::SelectCard | ReqKind::SelectCardOrPass => (Kind::Card, None),
            ReqKind::UpgradePhase => (Kind::Upgrade, None),
            _ => (Kind::Other, None),
        }
    }
}

/// A bot to ask: its label, what plays it and with what style.
pub struct Spec {
    pub label: String,
    pub setup: Setup,
    pub entrant: Entrant,
}

/// What the yardstick has seen: counters only.
pub struct Report {
    pub labels: Vec<String>,
    /// Human decisions by kind (a tile decision counts in both of its kinds).
    pub decisions: [u32; 8],
    /// The sum over those decisions of the chance of agreeing by picking at random.
    pub chance: [f64; 8],
    /// Per bot, the decisions it agreed on, by kind.
    pub same: Vec<[u32; 8]>,
    /// The human heroes' behaviour (the picks, the levels, and the table's pushes and endings).
    pub human: Behaviour,
    /// The other heroes of the same games (played by bots): only the level columns, the control
    /// for the human's.
    pub others: Behaviour,
    /// Per bot, the picks it makes at the human's own requests (minions and heroes).
    pub bots: Vec<Behaviour>,
    pub games: u32,
    /// Human records that could not be turned into a choice the engine offered.
    pub unreadable: u32,
    /// Replays that stopped before the end (a record that does not apply).
    pub stopped: u32,
    /// Why the first few of them stopped: the game and the engine's reason.
    pub stops: Vec<String>,
}

/// How many stop reasons `Report::stops` keeps.
const MAX_STOPS: usize = 16;

impl Report {
    pub fn new(specs: &[Spec]) -> Report {
        Report {
            labels: specs.iter().map(|s| s.label.clone()).collect(),
            decisions: [0; 8],
            chance: [0.0; 8],
            same: vec![[0; 8]; specs.len()],
            human: Behaviour::default(),
            others: Behaviour::default(),
            bots: vec![Behaviour::default(); specs.len()],
            games: 0,
            unreadable: 0,
            stopped: 0,
            stops: Vec::new(),
        }
    }

    /// Agreement by kind, one row per kind that has decisions.
    pub fn agreement_table(&self) -> String {
        let width = 15;
        let mut out = String::new();
        let _ = write!(out, "{:width$}  {:>6}  {:>7}", "kind", "n", "chance");
        for label in &self.labels {
            let _ = write!(out, "  {label:>16}");
        }
        let _ = writeln!(out);
        for kind in Kind::ALL {
            let k = kind.slot();
            let n = self.decisions[k] as usize;
            if n == 0 {
                continue;
            }
            let _ = write!(
                out,
                "{:width$}  {n:>6}  {:>6.1}%",
                kind.name(),
                100.0 * self.chance[k] / n as f64
            );
            for same in &self.same {
                let _ = write!(out, "  {:>16}", rate(same[k] as usize, n));
            }
            let _ = writeln!(out);
        }
        let _ = writeln!(
            out,
            "{} games; {} human records unreadable, {} games stopped early; each cell is the share of the human's decisions the bot would have picked the same way (95% interval)",
            self.games, self.unreadable, self.stopped
        );
        for stop in &self.stops {
            let _ = writeln!(out, "stopped: {stop}");
        }
        out
    }
}

/// Who a record is about: the hero index at the table.
fn hero_of(game: &Game, record: &Value) -> Option<u8> {
    let id = record.get("hero")?.as_str()?;
    game.heroes.iter().position(|g| g.id == id).map(|h| h as u8)
}

fn is_automatic(record: &Value) -> bool {
    matches!(record.get("automatic"), Some(Value::Bool(true)))
}

/// The zone a tile is in.
fn zone_of(game: &Game, sel: &Sel) -> Option<ZoneId> {
    let Sel::Hex(hex) = sel else { return None };
    let tile = game.board.tile_at(*hex)?;
    game.board.tile(tile).zone
}

/// Whether `answer` picks what `human` picked: exactly, and (for a tile) in the same zone.
fn same_choice(game: &Game, answer: &Answer, human: &Sel) -> (bool, bool) {
    match (answer, human) {
        (Answer::Sel(a), h) => {
            let exact = a == h;
            let zone = exact
                || matches!((zone_of(game, a), zone_of(game, h)), (Some(x), Some(y)) if x == y);
            (exact, zone)
        }
        (Answer::Skip, Sel::Choice(Choice::Skip)) => (true, true),
        (Answer::Upgrade { card, .. }, Sel::Card(c)) => (card == c, card == c),
        _ => (false, false),
    }
}

/// The chance of agreeing with `human` by picking an option of `request` at random: for a tile,
/// of landing in the same zone.
fn chance_of(game: &Game, request: &Request, human: &Sel) -> (f64, f64) {
    // Skipping is one more thing to pick where the request lets the player skip.
    let n = (request.options.len() + usize::from(request.can_skip)).max(1) as f64;
    let zone = zone_of(game, human).map_or(1.0 / n, |z| {
        request
            .options
            .iter()
            .filter(|o| zone_of(game, o) == Some(z))
            .count() as f64
            / n
    });
    (1.0 / n, zone)
}

/// Redoes one recorded game and asks every bot at every human decision. An error is a replay that
/// cannot be redone at all (the header, the rules version); a record that stops it halfway only
/// counts in `Report::stopped`.
pub fn replay_game(
    report: &mut Report,
    text: &str,
    specs: &[Spec],
    heroes: &[HeroDef],
) -> Result<(), String> {
    let mut lines = text.lines().filter(|l| !l.trim().is_empty());
    let first = lines.next().ok_or("empty replay")?;
    let setup = replay::Setup::parse(first).map_err(|e| e.to_string())?;
    let records: Vec<Value> = lines
        .map(|l| serde_json::from_str(l).map_err(|e| e.to_string()))
        .collect::<Result<_, _>>()?;
    let human_ids: Vec<&str> = records
        .iter()
        .filter(|r| r.get("type").and_then(Value::as_str) == Some("input") && !is_automatic(r))
        .filter_map(|r| r.get("hero")?.as_str())
        .collect();
    let board = Board::builtin(&setup.map).map_err(|e| e.to_string())?;
    // The bots answer every seat's questions here (the humans' own are recorded and always accepted), so the
    // bot-only offer filter is on for all of them.
    let seats = replay::BotSeats {
        tracks_reveals: true,
        offer_filter: u16::MAX,
        human_offer_filter: 0,
    };
    let mut r = replay::build_tracking(&setup, board, heroes, GameOptions { undo: true }, 0, seats)
        .map_err(|e| e.to_string())?;
    let mask: Vec<bool> = r
        .game
        .heroes
        .iter()
        .map(|g| human_ids.contains(&g.id.as_str()))
        .collect();
    let mut players = Vec::with_capacity(specs.len());
    for spec in specs {
        let player = Player::new(
            &spec.setup,
            &r.game,
            setup.seed as u64,
            &spec.entrant,
            &spec.entrant,
        )
        .map_err(|e| e.to_string())?;
        players.push(player);
    }
    let mut tracker = Tracker::only(&r.game, &r.st, mask.clone());
    let mut others = Tracker::only(&r.game, &r.st, mask.iter().map(|m| !m).collect());
    // The rewinds the table made cut the list: what remains is what the game went through.
    let decisions: Vec<&Value> = records.iter().filter(|r| replay::is_decision(r)).collect();
    let owned: Vec<Value> = decisions.iter().map(|r| (*r).clone()).collect();
    let order = replay::effective_indices(&owned, owned.len()).map_err(|e| e.to_string())?;
    let mut stopped = false;
    for record in order.iter().map(|&i| decisions[i]) {
        let kind = record.get("type").and_then(Value::as_str).unwrap_or("");
        if let Some(h) = hero_of(&r.game, record).filter(|&h| mask[h as usize]) {
            match kind {
                "commit" | "pass" | "finish_planning" => {
                    ask_plan(
                        report,
                        &r.game,
                        &agents_view(&r.st),
                        record,
                        kind,
                        h,
                        &mut players,
                    );
                }
                "input" if !is_automatic(record) => {
                    ask_input(
                        report,
                        &r.game,
                        &agents_view(&r.st),
                        record,
                        h,
                        &mut players,
                        &mut tracker,
                    );
                }
                _ => {}
            }
        }
        // Every hero's input, the humans' and the bots', for the attacks on heroes.
        if kind == "input"
            && let Some(h) = hero_of(&r.game, record)
            && let (Some(q), Some(sel)) = (r.st.request.as_ref(), record.get("sel"))
            && let Some(sel) = selection_from_json(&r.game, &r.st, h, sel)
        {
            let request = q.kind;
            tracker.strike_input(&r.game, &r.st, h, request, sel);
            others.strike_input(&r.game, &r.st, h, request, sel);
        }
        if let Err(e) = replay::apply(&mut r, record) {
            if report.stops.len() < MAX_STOPS {
                let id = serde_json::from_str::<Value>(first)
                    .ok()
                    .and_then(|v| v.get("game_id")?.as_str().map(str::to_string))
                    .unwrap_or_default();
                let record: String = record.to_string().chars().take(160).collect();
                let open = r.st.request.as_ref().map_or_else(
                    || "no open request".to_string(),
                    |q| {
                        let options: String =
                            format!("{:?}", q.options).chars().take(200).collect();
                        format!("{:?} for {:?}, options {options}", q.kind, q.player)
                    },
                );
                report.stops.push(format!("{id} at {record}: {e} ({open})"));
            }
            stopped = true;
            break;
        }
        tracker.observe(&r.game, &r.st);
        others.observe(&r.game, &r.st);
        tracker.settle(&r.game, &r.st);
        others.settle(&r.game, &r.st);
    }
    report.stopped += u32::from(stopped);
    let reason = if r.st.phase == Phase::GameOver {
        Reason::GameOver
    } else {
        Reason::MaxSteps
    };
    let winner = r.st.winner.or_else(|| {
        r.st.individual_winner
            .map(|h| r.game.heroes[h as usize].team)
    });
    // A game that stopped halfway has no ending, rounds or push count to add; what it showed
    // before (the picks, the levels) still counts.
    if stopped {
        tracker.sides.iter_mut().for_each(|s| s.pushes = 0);
    } else {
        tracker.finish(&r.game, &r.st, reason, winner, r.st.round);
    }
    for (team, side) in tracker.sides.iter().enumerate() {
        if r.game
            .heroes
            .iter()
            .zip(&mask)
            .any(|(g, &human)| human && g.team.index() == team)
        {
            report.human.merge(side);
        }
    }
    // The heroes nobody human played, in the same games: the control for the levels.
    for side in &others.sides {
        for i in 0..3 {
            report.others.level_sum[i] += side.level_sum[i];
            report.others.level_heroes[i] += side.level_heroes[i];
        }
        report.others.hero_attacks += side.hero_attacks;
        report.others.hero_blocked += side.hero_blocked;
        report.others.likely_attacks += side.likely_attacks;
        report.others.likely_blocked += side.likely_blocked;
        report.others.chance_milli += side.chance_milli;
        report.others.chance_n += side.chance_n;
    }
    report.games += 1;
    Ok(())
}

/// The card a human committed (or the pass, or "I am done") against what each bot would plan.
fn ask_plan(
    report: &mut Report,
    game: &Game,
    st: &State,
    record: &Value,
    kind: &str,
    hero: u8,
    players: &mut [Player],
) {
    let human = match kind {
        "commit" => {
            let card = record.get("card").and_then(Value::as_str).and_then(|id| {
                st.heroes[hero as usize]
                    .hand
                    .iter()
                    .copied()
                    .find(|c| game.cards[*c as usize].id == id)
            });
            match card {
                Some(card) => Plan::Commit(card),
                None => {
                    report.unreadable += 1;
                    return;
                }
            }
        }
        "pass" => Plan::Pass,
        _ => Plan::Finish,
    };
    let (slot, n) = if matches!(human, Plan::Commit(_)) {
        (
            Kind::Plan.slot(),
            st.heroes[hero as usize].hand.len().max(1),
        )
    } else {
        (Kind::Other.slot(), 1)
    };
    report.decisions[slot] += 1;
    report.chance[slot] += 1.0 / n as f64;
    for (b, player) in players.iter_mut().enumerate() {
        if player.plan(game, st, hero) == human {
            report.same[b][slot] += 1;
        }
    }
}

/// The state the bots decide on: the replay's own, with the questions that the offer filter narrowed to their
/// only option answered by the engine itself (the replay leaves them open: its log holds the answer).
fn agents_view(st: &State) -> State {
    let mut view = st.clone();
    view.answer_forced = true;
    view
}

/// A human's answer to the open request against what each bot would answer.
fn ask_input(
    report: &mut Report,
    game: &Game,
    st: &State,
    record: &Value,
    hero: u8,
    players: &mut [Player],
    tracker: &mut Tracker,
) {
    let (Some(request), Some(selection)) = (st.request.as_ref(), record.get("sel")) else {
        report.unreadable += 1;
        return;
    };
    // A question that the filter narrowed to its only option is no choice of the human's: it counts for nobody.
    if request.forced {
        return;
    }
    let Some(human) = selection_from_json(game, st, hero, selection) else {
        report.unreadable += 1;
        return;
    };
    let (kind, second) = Kind::of_request(request.kind);
    let (exact, zone) = chance_of(game, request, &human);
    let (slot, second_slot) = (kind.slot(), second.map(Kind::slot));
    report.decisions[slot] += 1;
    // The first kind of a tile request is the zone row; its second kind is the exact tile.
    report.chance[slot] += if second.is_some() { zone } else { exact };
    if let Some(s) = second_slot {
        report.decisions[s] += 1;
        report.chance[s] += exact;
    }
    let is_pick = matches!(
        request.kind,
        ReqKind::SelectUnit | ReqKind::SelectUnitOrToken
    );
    if let (true, Sel::Entity(unit)) = (is_pick, human) {
        tracker.pick(game, st, hero, unit);
    }
    let owned = [hero];
    let ask = Ask {
        request,
        owned: &owned,
        owner: hero,
    };
    for (b, player) in players.iter_mut().enumerate() {
        let Some(answer) = player.answer(game, st, &ask) else {
            continue;
        };
        let (is_exact, in_zone) = same_choice(game, &answer, &human);
        report.same[b][slot] += u32::from(if second.is_some() { in_zone } else { is_exact });
        if let Some(s) = second_slot {
            report.same[b][s] += u32::from(is_exact);
        }
        if let (true, Answer::Sel(Sel::Entity(unit))) = (is_pick, answer) {
            match enemy_pick(game, st, hero, unit) {
                Some(Picked::Minion) => report.bots[b].enemy_minions += 1,
                Some(Picked::Hero) => report.bots[b].enemy_heroes += 1,
                None => {}
            }
        }
    }
}

/// `thumb`, `thumb:STYLE`, `classic` or `hybrid` as a bot to ask.
pub fn parse_spec(text: &str, template: &Setup) -> Result<Spec, String> {
    let (name, style) = text.split_once(':').unwrap_or((text, "brawler"));
    let bot = match name {
        "thumb" => Bot::Thumb,
        "classic" => Bot::Classic,
        "hybrid" => Bot::Hybrid,
        other => {
            return Err(format!(
                "{other:?} is not a bot: thumb[:STYLE], classic[:STYLE] or hybrid[:STYLE]"
            ));
        }
    };
    let entrant = Entrant::parse(style).map_err(|e| e.to_string())?;
    if entrant.tweaks.net.is_some() {
        return Err(format!(
            "{text:?}: +NET is the league's (--net); this one plays with --model"
        ));
    }
    Ok(Spec {
        label: text.to_string(),
        setup: Setup {
            bot,
            ..template.clone()
        },
        entrant,
    })
}
