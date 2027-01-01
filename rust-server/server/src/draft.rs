//! The hero draft rules (`goa2/draft/`: `models.py`, `modes.py`, `service.py`, `errors.py`).
//!
//! **Pure:** no network, no clock, no disk, no tokens. The server (`draft_registry.rs`,
//! `rest_draft.rs`, `draft_ws.rs`) only brings the input, keeps the drafts and sends the output. Whoever
//! calls passes the time (`now`) and the draw (`PyRandom`, CPython's `random.Random`, so the test can
//! repeat in Rust what Python drew with the same seed).
//!
//! Each function does the checks **in Python's order** and only then changes the draft, but, as in
//! Python, `start` leaves behind what it already wrote when it refuses midway (team sizes, hero list,
//! coin and sequence): the draft view shows that and the probe checks it.

use goa2::domain::board::Team;
use goa2::domain::state::GameType;
use goa2::engine::clock::TimeControl;
use goa2::py::PyRandom;
use serde_json::{Map, Value, json};
use std::fmt;

/// `MAX_PLAYERS`: the largest bracket the engine accepts (5v5).
pub const MAX_PLAYERS: usize = 10;
/// Difficulty stars of whoever enters the chaos mode draw: all the heroes.
pub const FULL_ROSTER_STARS: u8 = 4;
/// `MAX_PLAYER_NAME_LENGTH`: what fits on a player's nameplate.
pub const MAX_NAME_CHARS: usize = 20;
/// Player totals in the teams that are a real bracket (`VALID_TOTALS`).
pub const VALID_TOTALS: [usize; 6] = [2, 4, 5, 6, 8, 10];

/// The spaces of Python's `str.strip()`: Unicode's plus the separators `\x1c` to `\x1f`.
fn is_py_space(c: char) -> bool {
    c.is_whitespace() || ('\u{1c}'..='\u{1f}').contains(&c)
}

/// `_normalize_lobby_name`: strips the spaces at the ends and cuts to 20 characters. `None` is a blank
/// name (Pydantic refuses with `name must not be blank`).
pub fn normalize_name(text: &str) -> Option<String> {
    let cleaned: String = text
        .trim_matches(is_py_space)
        .chars()
        .take(MAX_NAME_CHARS)
        .collect();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// The error family: gives the HTTP status (`DraftError.status_code` and the subclasses).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Fault {
    /// `DraftNotFoundError`, 404.
    NotFound,
    /// `PlayerNotFoundError`, 404.
    PlayerNotFound,
    /// `DraftFullError`, 409.
    Full,
    /// `NotHostError`, 403.
    NotHost,
    /// `NotActingCaptainError`, 403.
    NotActingCaptain,
    /// `InvalidDraftPhaseError`, 409.
    InvalidPhase,
    /// `HeroUnavailableError`, 409.
    HeroUnavailable,
    /// `HeroNotClaimableError`, 409.
    HeroNotClaimable,
    /// `InvalidTeamError`, 400.
    InvalidTeam,
    /// `ChaosRequiresFullRosterError`, 400.
    ChaosNeedsFullRoster,
    /// An `HTTPException(400)` from the route, which is not a draft error (`start`: total players).
    BadRequest,
}

impl Fault {
    pub fn status(self) -> u16 {
        match self {
            Fault::NotFound | Fault::PlayerNotFound => 404,
            Fault::NotHost | Fault::NotActingCaptain => 403,
            Fault::Full
            | Fault::InvalidPhase
            | Fault::HeroUnavailable
            | Fault::HeroNotClaimable => 409,
            Fault::InvalidTeam | Fault::ChaosNeedsFullRoster | Fault::BadRequest => 400,
        }
    }
}

/// A draft error: the family and the `detail` text, Python's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DraftError {
    pub fault: Fault,
    pub message: String,
}

impl DraftError {
    pub fn new(fault: Fault, message: impl Into<String>) -> DraftError {
        DraftError {
            fault,
            message: message.into(),
        }
    }
}

impl fmt::Display for DraftError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DraftError {}

type Res<T = ()> = Result<T, DraftError>;

/// `DraftStatus`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Lobby,
    Drafting,
    Claiming,
    Complete,
}

impl Status {
    pub fn name(self) -> &'static str {
        match self {
            Status::Lobby => "LOBBY",
            Status::Drafting => "DRAFTING",
            Status::Claiming => "CLAIMING",
            Status::Complete => "COMPLETE",
        }
    }
}

/// `DraftActionType`.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Ban,
    Pick,
}

impl Action {
    pub fn name(self) -> &'static str {
        match self {
            Action::Ban => "BAN",
            Action::Pick => "PICK",
        }
    }
}

/// A step of the sequence: who acts (the team's captain) and what they do.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct Step {
    pub index: usize,
    pub action: Action,
    pub team: Team,
}

/// The draft modes (`DRAFT_MODES`, in Python's order). The first three are captain drafts; the last two
/// deal heroes to the players (`is_dealt`).
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    SequentialBanPick,
    SimpleDraft,
    Chaos,
    AllRandom,
    SingleDraft,
}

/// A chaos mode round: the order of the bans and of the picks, in positions relative to the team
/// that won the coin (`A` is it, `B` is the other). An n against n uses the first n rounds.
const CHAOS_ROUNDS: [(&str, &str); 5] = [
    ("AB", "AB"),
    ("BA", "BA"),
    ("AB", "BA"),
    ("BA", "AB"),
    ("BA", "BA"),
];
const CHAOS_MIN_TEAM_SIZE: usize = 2;
const CHAOS_MAX_TEAM_SIZE: usize = CHAOS_ROUNDS.len();
/// Each ban and pick spends a hero (4n); the draft ends with four that nobody touched.
const CHAOS_UNUSED_HEROES: usize = 4;

impl Mode {
    pub const ALL: [Mode; 5] = [
        Mode::SequentialBanPick,
        Mode::SimpleDraft,
        Mode::Chaos,
        Mode::AllRandom,
        Mode::SingleDraft,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Mode::SequentialBanPick => "sequential_ban_pick",
            Mode::SimpleDraft => "simple_draft",
            Mode::Chaos => "chaos",
            Mode::AllRandom => "all_random",
            Mode::SingleDraft => "single_draft",
        }
    }

    pub fn description(self) -> &'static str {
        match self {
            Mode::SequentialBanPick => {
                "Ban pair before each pick pair; one captain drafts per team."
            }
            Mode::SimpleDraft => "No bans; snake picks starting with one pick for the first team.",
            Mode::Chaos => "A random slice of the roster is the whole draft.",
            Mode::AllRandom => "Every player is dealt one random hero and the game starts at once.",
            Mode::SingleDraft => {
                "Every player is dealt 3 heroes in secret and picks one; \
                 picks are revealed when the game starts."
            }
        }
    }

    pub fn from_name(name: &str) -> Option<Mode> {
        Mode::ALL.into_iter().find(|m| m.name() == name)
    }

    /// The players act for themselves: no captains, sequence, hero list or coin.
    pub fn is_dealt(self) -> bool {
        matches!(self, Mode::AllRandom | Mode::SingleDraft)
    }

    /// `DraftMode.hero_pool`: the heroes in play. Only chaos trims (and draws).
    pub fn hero_pool(
        self,
        all_heroes: &[String],
        red_size: usize,
        blue_size: usize,
        rng: &mut PyRandom,
    ) -> Res<Vec<String>> {
        if self != Mode::Chaos {
            return Ok(all_heroes.to_vec());
        }
        let per_team = chaos_players_per_team(red_size, blue_size)?;
        let size = 4 * per_team + CHAOS_UNUSED_HEROES;
        if all_heroes.len() < size {
            return Err(DraftError::new(
                Fault::InvalidPhase,
                format!(
                    "Chaos Draft needs {size} heroes for {per_team}v{per_team}, but only {} are available",
                    all_heroes.len()
                ),
            ));
        }
        let mut shuffled = all_heroes.to_vec();
        rng.shuffle(&mut shuffled);
        shuffled.truncate(size);
        Ok(shuffled)
    }

    /// `DraftMode.build_sequence`.
    pub fn build_sequence(self, red_size: usize, blue_size: usize, first: Team) -> Res<Vec<Step>> {
        let mut steps = Vec::new();
        let mut push = |action: Action, team: Team| {
            steps.push(Step {
                index: steps.len(),
                action,
                team,
            });
        };
        let second = first.other();
        let size = [red_size, blue_size];
        match self {
            Mode::SequentialBanPick => {
                let mut counts = [0usize; 2];
                for round in 0..red_size.max(blue_size) {
                    let bans = if round % 2 == 0 {
                        [first, second]
                    } else {
                        [second, first]
                    };
                    for team in bans {
                        push(Action::Ban, team);
                    }
                    let picks = if round == 0 {
                        [first, second]
                    } else {
                        [second, first]
                    };
                    for team in picks {
                        if counts[team.index()] >= size[team.index()] {
                            continue;
                        }
                        push(Action::Pick, team);
                        counts[team.index()] += 1;
                    }
                }
            }
            Mode::SimpleDraft => {
                let mut counts = [0usize; 2];
                let (mut turn, mut quota) = (first, 1usize);
                while counts[first.index()] < size[first.index()]
                    || counts[second.index()] < size[second.index()]
                {
                    let remaining = size[turn.index()].saturating_sub(counts[turn.index()]);
                    for _ in 0..quota.min(remaining) {
                        push(Action::Pick, turn);
                        counts[turn.index()] += 1;
                    }
                    turn = turn.other();
                    quota = 2;
                }
            }
            // `start` never asks a dealt mode for a sequence.
            Mode::AllRandom | Mode::SingleDraft => {}
            Mode::Chaos => {
                let per_team = chaos_players_per_team(red_size, blue_size)?;
                let team_for = |slot: char| if slot == 'A' { first } else { second };
                for (bans, picks) in CHAOS_ROUNDS.iter().take(per_team) {
                    for (action, order) in [(Action::Ban, bans), (Action::Pick, picks)] {
                        for slot in order.chars() {
                            push(action, team_for(slot));
                        }
                    }
                }
            }
        }
        Ok(steps)
    }
}

/// `_chaos_players_per_team`: chaos asks for equal teams, from 2 to 5.
fn chaos_players_per_team(red_size: usize, blue_size: usize) -> Res<usize> {
    if red_size != blue_size {
        return Err(DraftError::new(
            Fault::InvalidPhase,
            format!("Chaos Draft requires equal teams; got {red_size} vs {blue_size}"),
        ));
    }
    if !(CHAOS_MIN_TEAM_SIZE..=CHAOS_MAX_TEAM_SIZE).contains(&red_size) {
        return Err(DraftError::new(
            Fault::InvalidPhase,
            format!(
                "Chaos Draft supports {CHAOS_MIN_TEAM_SIZE}v{CHAOS_MIN_TEAM_SIZE} through \
                 {CHAOS_MAX_TEAM_SIZE}v{CHAOS_MAX_TEAM_SIZE}; got {red_size}v{blue_size}"
            ),
        ));
    }
    Ok(red_size)
}

/// `_require_full_roster_for_chaos`.
fn require_full_roster_for_chaos(mode: Mode, max_hero_stars: u8) -> Res {
    if mode == Mode::Chaos && max_hero_stars != FULL_ROSTER_STARS {
        return Err(DraftError::new(
            Fault::ChaosNeedsFullRoster,
            "Chaos Draft needs the full hero roster; set max_hero_stars to 4",
        ));
    }
    Ok(())
}

/// `DraftPlayer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Player {
    pub id: String,
    pub display_name: String,
    pub team: Option<Team>,
    pub is_host: bool,
    pub is_captain: bool,
    pub claimed_hero: Option<String>,
}

impl Player {
    fn new(id: String, display_name: String, is_host: bool) -> Player {
        Player {
            id,
            display_name,
            team: None,
            is_host,
            is_captain: false,
            claimed_hero: None,
        }
    }

    /// `model_dump(mode="json")`.
    pub fn to_json(&self) -> Value {
        json!({
            "id": self.id,
            "display_name": self.display_name,
            "team": self.team.map(Team::name),
            "is_host": self.is_host,
            "is_captain": self.is_captain,
            "claimed_hero": self.claimed_hero,
        })
    }
}

/// A `PATCH /settings` field that can stay as it is or receive a value (including `null`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Change<T> {
    Keep,
    Set(T),
}

/// `update_settings`: what the host changes in the lobby. What is missing stays as it is.
#[derive(Clone, Debug)]
pub struct Settings {
    pub map_name: Option<String>,
    pub game_type: Option<GameType>,
    pub mode: Option<Mode>,
    pub cheats: Option<bool>,
    pub max_hero_stars: Option<u8>,
    pub time_control: Change<Option<TimeControl>>,
}

/// What `POST /drafts` asks for, already checked: the host, the map, the game type and the mode.
#[derive(Clone, Debug)]
pub struct NewDraft {
    pub host_name: String,
    pub map_name: String,
    pub game_type: GameType,
    pub mode: Mode,
    pub cheats: bool,
    pub max_hero_stars: u8,
    pub time_control: Option<TimeControl>,
}

/// `DraftState`.
#[derive(Clone, Debug)]
pub struct Draft {
    pub draft_id: String,
    pub status: Status,
    pub map_name: String,
    pub game_type: GameType,
    pub mode: Mode,
    pub cheats: bool,
    /// Maximum difficulty (1 to 4 stars) of whoever enters the draw. 4 is the whole cast.
    pub max_hero_stars: u8,
    pub time_control: Option<TimeControl>,
    pub red_size: usize,
    pub blue_size: usize,
    pub players: Vec<Player>,
    pub hero_pool: Vec<String>,
    /// `(player_id, hand)`: the heroes dealt to each player (`single_draft`), in player order. While
    /// drafting, each client only receives its own (`view_json`).
    pub offers: Vec<(String, Vec<String>)>,
    pub sequence: Vec<Step>,
    pub current_index: usize,
    pub bans: [Vec<String>; 2],
    pub picks: [Vec<String>; 2],
    pub first_team: Option<Team>,
    pub game_id: Option<String>,
    pub created_at: f64,
}

fn game_type_name(game_type: GameType) -> &'static str {
    match game_type {
        GameType::Quick => "QUICK",
        GameType::Long => "LONG",
    }
}

impl Draft {
    /// `create_draft`: the host joins as `p1`.
    pub fn new(draft_id: String, now: f64, spec: NewDraft) -> Res<Draft> {
        require_full_roster_for_chaos(spec.mode, spec.max_hero_stars)?;
        Ok(Draft {
            draft_id,
            status: Status::Lobby,
            map_name: spec.map_name,
            game_type: spec.game_type,
            mode: spec.mode,
            cheats: spec.cheats,
            max_hero_stars: spec.max_hero_stars,
            time_control: spec.time_control,
            red_size: 0,
            blue_size: 0,
            players: vec![Player::new("p1".into(), spec.host_name, true)],
            hero_pool: Vec::new(),
            offers: Vec::new(),
            sequence: Vec::new(),
            current_index: 0,
            bans: [Vec::new(), Vec::new()],
            picks: [Vec::new(), Vec::new()],
            first_team: None,
            game_id: None,
            created_at: now,
        })
    }

    /// `draft_view_payload`: the draft as player `me` sees it (`None` is the spectator). While drafting,
    /// the dealt hands and the picks made from them stay secret until the draft resolves. The only way
    /// out of the draft for a client.
    pub fn view_json(&self, me: Option<&str>) -> Value {
        if self.status != Status::Drafting {
            return self.to_json();
        }
        let mine = |id: &str| Some(id) == me;
        let mut shown = self.clone();
        shown.offers.retain(|(id, _)| mine(id));
        for p in shown.players.iter_mut().filter(|p| !mine(&p.id)) {
            p.claimed_hero = None;
        }
        shown.to_json()
    }

    /// `model_dump(mode="json")`, the keys in Python's order. Holds every secret.
    fn to_json(&self) -> Value {
        let teams = |lists: &[Vec<String>; 2]| json!({"RED": lists[0], "BLUE": lists[1]});
        let mut m = Map::new();
        m.insert("draft_id".into(), json!(self.draft_id));
        m.insert("status".into(), json!(self.status.name()));
        m.insert("map_name".into(), json!(self.map_name));
        m.insert("game_type".into(), json!(game_type_name(self.game_type)));
        m.insert("draft_mode".into(), json!(self.mode.name()));
        m.insert("cheats".into(), json!(self.cheats));
        m.insert("max_hero_stars".into(), json!(self.max_hero_stars));
        m.insert(
            "time_control".into(),
            self.time_control
                .as_ref()
                .map_or(Value::Null, TimeControl::to_json),
        );
        m.insert("red_size".into(), json!(self.red_size));
        m.insert("blue_size".into(), json!(self.blue_size));
        m.insert(
            "players".into(),
            Value::Array(self.players.iter().map(Player::to_json).collect()),
        );
        m.insert("hero_pool".into(), json!(self.hero_pool));
        m.insert(
            "offers".into(),
            Value::Object(
                self.offers
                    .iter()
                    .map(|(id, hand)| (id.clone(), json!(hand)))
                    .collect(),
            ),
        );
        m.insert(
            "sequence".into(),
            Value::Array(
                self.sequence
                    .iter()
                    .map(|s| json!({"index": s.index, "action": s.action.name(), "team": s.team.name()}))
                    .collect(),
            ),
        );
        m.insert("current_index".into(), json!(self.current_index));
        m.insert("bans".into(), teams(&self.bans));
        m.insert("picks".into(), teams(&self.picks));
        m.insert("first_team".into(), json!(self.first_team.map(Team::name)));
        m.insert("game_id".into(), json!(self.game_id));
        m.insert("created_at".into(), json!(self.created_at));
        Value::Object(m)
    }

    fn require_phase(&self, expected: Status) -> Res {
        if self.status != expected {
            return Err(DraftError::new(
                Fault::InvalidPhase,
                format!(
                    "Expected draft phase {}, but draft is {}",
                    expected.name(),
                    self.status.name()
                ),
            ));
        }
        Ok(())
    }

    /// `get_player`: the player's slot in the list.
    fn seat(&self, player_id: &str) -> Res<usize> {
        self.players
            .iter()
            .position(|p| p.id == player_id)
            .ok_or_else(|| {
                DraftError::new(
                    Fault::PlayerNotFound,
                    format!("Player '{player_id}' not found"),
                )
            })
    }

    pub fn player(&self, player_id: &str) -> Option<&Player> {
        self.players.iter().find(|p| p.id == player_id)
    }

    fn members(&self, team: Team) -> impl Iterator<Item = &Player> {
        self.players.iter().filter(move |p| p.team == Some(team))
    }

    /// `_ensure_captains`: each team with humans has exactly one captain (the first, if missing).
    fn ensure_captains(&mut self) {
        for team in [Team::Red, Team::Blue] {
            let mut members: Vec<&mut Player> = self
                .players
                .iter_mut()
                .filter(|p| p.team == Some(team))
                .collect();
            if members.is_empty() {
                continue;
            }
            if !members.iter().any(|p| p.is_captain) {
                members[0].is_captain = true;
            }
            let mut seen = false;
            for p in members {
                if p.is_captain && !seen {
                    seen = true;
                } else if p.is_captain {
                    p.is_captain = false;
                }
            }
        }
    }

    /// `update_settings`: only in the lobby; changes nothing if the mode and stars combination is refused.
    pub fn update_settings(&mut self, s: Settings) -> Res {
        self.require_phase(Status::Lobby)?;
        require_full_roster_for_chaos(
            s.mode.unwrap_or(self.mode),
            s.max_hero_stars.unwrap_or(self.max_hero_stars),
        )?;
        if let Some(mode) = s.mode {
            self.mode = mode;
        }
        if let Some(map_name) = s.map_name {
            self.map_name = map_name;
        }
        if let Some(game_type) = s.game_type {
            self.game_type = game_type;
        }
        if let Some(cheats) = s.cheats {
            self.cheats = cheats;
        }
        if let Some(stars) = s.max_hero_stars {
            self.max_hero_stars = stars;
        }
        if let Change::Set(time_control) = s.time_control {
            self.time_control = time_control;
        }
        Ok(())
    }

    /// `join`: the next `p<n>`.
    pub fn join(&mut self, display_name: String) -> Res<&Player> {
        self.require_phase(Status::Lobby)?;
        if self.players.len() >= MAX_PLAYERS {
            return Err(DraftError::new(
                Fault::Full,
                format!("Lobby is full ({MAX_PLAYERS} players max)"),
            ));
        }
        let id = format!("p{}", self.players.len() + 1);
        self.players.push(Player::new(id, display_name, false));
        Ok(&self.players[self.players.len() - 1])
    }

    pub fn set_team(&mut self, player_id: &str, team: Team) -> Res {
        self.require_phase(Status::Lobby)?;
        let i = self.seat(player_id)?;
        self.players[i].team = Some(team);
        self.players[i].is_captain = false;
        self.ensure_captains();
        Ok(())
    }

    /// `leave_team`: the player goes back to being a lobby spectator.
    pub fn leave_team(&mut self, player_id: &str) -> Res {
        self.require_phase(Status::Lobby)?;
        let i = self.seat(player_id)?;
        self.players[i].team = None;
        self.players[i].is_captain = false;
        self.ensure_captains();
        Ok(())
    }

    /// `randomize_teams`: splits the players as evenly as possible (the first of the draw go
    /// to red; with one left over, it goes to blue).
    pub fn randomize_teams(&mut self, rng: &mut PyRandom) -> Res {
        self.require_phase(Status::Lobby)?;
        let mut order: Vec<usize> = (0..self.players.len()).collect();
        rng.shuffle(&mut order);
        for p in &mut self.players {
            p.team = None;
            p.is_captain = false;
        }
        let half = order.len() / 2;
        for (i, seat) in order.into_iter().enumerate() {
            self.players[seat].team = Some(if i < half { Team::Red } else { Team::Blue });
        }
        self.ensure_captains();
        Ok(())
    }

    pub fn set_captain(&mut self, player_id: &str) -> Res {
        self.require_phase(Status::Lobby)?;
        let i = self.seat(player_id)?;
        let Some(team) = self.players[i].team else {
            return Err(DraftError::new(
                Fault::InvalidTeam,
                "Player must be on a team to be captain",
            ));
        };
        for p in self.players.iter_mut().filter(|p| p.team == Some(team)) {
            p.is_captain = p.id == player_id;
        }
        Ok(())
    }

    /// `start_draft`. `all_heroes` are the heroes that fit under the star cap, in registry
    /// order. As in Python, a refusal after `red_size`/`blue_size` does not undo them, and a
    /// captain draft's refusal for lack of heroes also leaves the list, the coin and the sequence
    /// in the lobby.
    pub fn start(&mut self, all_heroes: &[String], rng: &mut PyRandom) -> Res {
        self.require_phase(Status::Lobby)?;
        for team in [Team::Red, Team::Blue] {
            let mut members = self.members(team).peekable();
            if members.peek().is_none() {
                return Err(DraftError::new(
                    Fault::InvalidPhase,
                    format!("Team {} has no players", team.name()),
                ));
            }
            if !members.any(|p| p.is_captain) {
                return Err(DraftError::new(
                    Fault::InvalidPhase,
                    format!("Team {} has no captain", team.name()),
                ));
            }
        }
        let red = self.members(Team::Red).count();
        let blue = self.members(Team::Blue).count();
        if red.abs_diff(blue) > 1 {
            return Err(DraftError::new(
                Fault::InvalidPhase,
                format!("Teams must be balanced (size difference <= 1); got {red} vs {blue}"),
            ));
        }
        require_full_roster_for_chaos(self.mode, self.max_hero_stars)?;
        self.red_size = red;
        self.blue_size = blue;
        match self.mode {
            Mode::AllRandom => {
                for (seat, hand) in self.deal(all_heroes, rng, 1)? {
                    self.players[seat].claimed_hero = hand.into_iter().next();
                }
                // Nothing left to choose.
                self.status = Status::Claiming;
                return Ok(());
            }
            Mode::SingleDraft => {
                self.offers = self
                    .deal(all_heroes, rng, 3)?
                    .into_iter()
                    .map(|(seat, hand)| (self.players[seat].id.clone(), hand))
                    .collect();
                self.status = Status::Drafting;
                return Ok(());
            }
            Mode::SequentialBanPick | Mode::SimpleDraft | Mode::Chaos => {}
        }
        self.hero_pool = self.mode.hero_pool(all_heroes, red, blue, rng)?;
        let first = rng.choice(&[Team::Red, Team::Blue]);
        self.first_team = Some(first);
        self.sequence = self.mode.build_sequence(red, blue, first)?;
        if self.hero_pool.len() < self.sequence.len() {
            return Err(DraftError::new(
                Fault::InvalidPhase,
                format!(
                    "Only {} heroes at \u{2264}{}\u{2605}, but this draft needs {} (bans + picks). \
                     Raise the star cap or use fewer players/bans.",
                    self.hero_pool.len(),
                    self.max_hero_stars,
                    self.sequence.len()
                ),
            ));
        }
        self.current_index = 0;
        self.status = Status::Drafting;
        Ok(())
    }

    /// `_deal`: `per_player` distinct heroes to every player on a team, as `(seat, hand)`.
    fn deal(
        &self,
        all_heroes: &[String],
        rng: &mut PyRandom,
        per_player: usize,
    ) -> Res<Vec<(usize, Vec<String>)>> {
        let seats: Vec<usize> = (0..self.players.len())
            .filter(|&i| self.players[i].team.is_some())
            .collect();
        let need = per_player * seats.len();
        // `sample` only fails when there are fewer heroes than `need`.
        let Ok(dealt) = rng.sample(all_heroes, need) else {
            return Err(DraftError::new(
                Fault::InvalidPhase,
                format!(
                    "Only {} heroes at \u{2264}{}\u{2605}, but dealing {per_player} to each of {} \
                     players needs {need}. Raise the star cap.",
                    all_heroes.len(),
                    self.max_hero_stars,
                    seats.len()
                ),
            ));
        };
        Ok(seats
            .into_iter()
            .zip(dealt.chunks(per_player).map(<[String]>::to_vec))
            .collect())
    }

    /// `available_heroes`: what nobody banned or picked, in list order.
    pub fn available_heroes(&self) -> Vec<&str> {
        self.hero_pool
            .iter()
            .map(String::as_str)
            .filter(|h| {
                !self
                    .bans
                    .iter()
                    .chain(&self.picks)
                    .any(|taken| taken.iter().any(|t| t == h))
            })
            .collect()
    }

    /// `SingleDraftMode.apply`: any seated player picks from their own hand, and may change the pick
    /// until the last one has picked.
    fn pick_from_hand(&mut self, player_id: &str, hero: &str) -> Res {
        let i = self.seat(player_id)?;
        if !self
            .offers
            .iter()
            .any(|(id, hand)| id == player_id && hand.iter().any(|h| h == hero))
        {
            return Err(DraftError::new(
                Fault::HeroUnavailable,
                format!("Hero '{hero}' was not dealt to you"),
            ));
        }
        self.players[i].claimed_hero = Some(hero.to_string());
        if self
            .players
            .iter()
            .all(|p| p.team.is_none() || p.claimed_hero.is_some())
        {
            self.status = Status::Claiming;
        }
        Ok(())
    }

    /// `apply_action`: the captain of the team whose turn it is bans or picks; in `single_draft`, each
    /// player picks their own.
    pub fn apply_action(&mut self, player_id: &str, hero: &str) -> Res {
        self.require_phase(Status::Drafting)?;
        if self.mode == Mode::SingleDraft {
            return self.pick_from_hand(player_id, hero);
        }
        let step = self
            .sequence
            .get(self.current_index)
            .copied()
            .ok_or_else(|| DraftError::new(Fault::InvalidPhase, "The draft has no step left"))?;
        let i = self.seat(player_id)?;
        let player = &self.players[i];
        if !(player.is_captain && player.team == Some(step.team)) {
            return Err(DraftError::new(
                Fault::NotActingCaptain,
                format!(
                    "Only team {}'s captain may act on this step",
                    step.team.name()
                ),
            ));
        }
        if !self.available_heroes().contains(&hero) {
            return Err(DraftError::new(
                Fault::HeroUnavailable,
                format!("Hero '{hero}' is not available"),
            ));
        }
        let list = match step.action {
            Action::Ban => &mut self.bans,
            Action::Pick => &mut self.picks,
        };
        list[step.team.index()].push(hero.to_string());
        self.current_index += 1;
        if self.current_index >= self.sequence.len() {
            self.status = Status::Claiming;
        }
        Ok(())
    }

    /// `claim_hero`: each player chooses their own among the heroes their team picked.
    pub fn claim_hero(&mut self, player_id: &str, hero: &str) -> Res {
        self.require_phase(Status::Claiming)?;
        let i = self.seat(player_id)?;
        let Some(team) = self.players[i].team else {
            return Err(DraftError::new(Fault::InvalidTeam, "Player has no team"));
        };
        if !self.picks[team.index()].iter().any(|h| h == hero) {
            return Err(DraftError::new(
                Fault::HeroNotClaimable,
                format!("Hero '{hero}' was not drafted by your team"),
            ));
        }
        if self
            .players
            .iter()
            .any(|p| p.id != player_id && p.claimed_hero.as_deref() == Some(hero))
        {
            return Err(DraftError::new(
                Fault::HeroNotClaimable,
                format!("Hero '{hero}' already claimed"),
            ));
        }
        self.players[i].claimed_hero = Some(hero.to_string());
        Ok(())
    }

    /// `is_ready_to_create_game`: only those on a team play; the others are lobby spectators
    /// and do not hold up the game.
    pub fn is_ready_to_create_game(&self) -> bool {
        let mut participants = self.players.iter().filter(|p| p.team.is_some()).peekable();
        self.status == Status::Claiming
            && participants.peek().is_some()
            && participants.all(|p| p.claimed_hero.is_some())
    }

    /// `team_hero_lists`: each team's heroes, in player order.
    pub fn team_hero_lists(&self) -> (Vec<String>, Vec<String>) {
        let heroes = |team: Team| {
            self.members(team)
                .filter_map(|p| p.claimed_hero.clone())
                .collect()
        };
        (heroes(Team::Red), heroes(Team::Blue))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heroes(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("H{i:02}")).collect()
    }

    fn rng() -> PyRandom {
        PyRandom::from_int(7)
    }

    fn new_draft(mode: Mode, max_hero_stars: u8) -> NewDraft {
        NewDraft {
            host_name: "Ana".into(),
            map_name: "forgotten_island".into(),
            game_type: GameType::Long,
            mode,
            cheats: false,
            max_hero_stars,
            time_control: None,
        }
    }

    /// A lobby with `red` and `blue` players on the teams (the first of each team is the captain).
    fn lobby(mode: Mode, red: usize, blue: usize) -> Draft {
        let mut d = Draft::new("abc".into(), 1.5, new_draft(mode, 4)).unwrap();
        for i in 1..red + blue {
            d.join(format!("Player {i}")).unwrap();
        }
        for i in 0..red + blue {
            let team = if i < red { Team::Red } else { Team::Blue };
            d.set_team(&format!("p{}", i + 1), team).unwrap();
        }
        d
    }

    fn fault(result: Res) -> (Fault, String) {
        let e = result.unwrap_err();
        (e.fault, e.message)
    }

    fn shape(steps: &[Step]) -> String {
        steps
            .iter()
            .map(|s| {
                format!(
                    "{}{}",
                    if s.action == Action::Ban { 'b' } else { 'p' },
                    if s.team == Team::Red { 'R' } else { 'B' }
                )
            })
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn names_are_stripped_like_python_and_cut_at_twenty_characters() {
        assert_eq!(normalize_name("  Ana \t").as_deref(), Some("Ana"));
        assert_eq!(
            normalize_name("\u{1f}\u{a0}x\u{3000}").as_deref(),
            Some("x")
        );
        assert_eq!(normalize_name(" \u{1c}\n "), None);
        assert_eq!(
            normalize_name(&format!("  {}  ", "é".repeat(30)))
                .unwrap()
                .chars()
                .count(),
            20
        );
    }

    #[test]
    fn the_sequences_are_the_ones_of_the_python_modes() {
        // `tests/draft/test_draft_modes.py` and the reading of `modes.py`, with red first.
        let seq =
            |mode: Mode, red, blue, first| shape(&mode.build_sequence(red, blue, first).unwrap());
        assert_eq!(
            seq(Mode::SequentialBanPick, 2, 2, Team::Red),
            "bR bB pR pB bB bR pB pR"
        );
        assert_eq!(
            seq(Mode::SequentialBanPick, 2, 2, Team::Blue),
            "bB bR pB pR bR bB pR pB"
        );
        // Teams of different sizes: the smaller one stops picking earlier.
        assert_eq!(
            seq(Mode::SequentialBanPick, 2, 1, Team::Red),
            "bR bB pR pB bB bR pR"
        );
        assert_eq!(seq(Mode::SimpleDraft, 2, 2, Team::Red), "pR pB pB pR");
        assert_eq!(
            seq(Mode::SimpleDraft, 3, 3, Team::Blue),
            "pB pR pR pB pB pR"
        );
        assert_eq!(seq(Mode::SimpleDraft, 1, 1, Team::Red), "pR pB");
        assert_eq!(seq(Mode::Chaos, 2, 2, Team::Red), "bR bB pR pB bB bR pB pR");
        // Chaos 3v3: the third round is (AB, BA).
        assert_eq!(
            seq(Mode::Chaos, 3, 3, Team::Red),
            "bR bB pR pB bB bR pB pR bR bB pB pR"
        );
        let numbered = Mode::Chaos.build_sequence(2, 2, Team::Red).unwrap();
        assert!(numbered.iter().enumerate().all(|(i, s)| s.index == i));
        // Rounds 4 and 5, which only 4v4 and 5v5 reach.
        assert_eq!(
            seq(Mode::SequentialBanPick, 5, 5, Team::Red),
            "bR bB pR pB bB bR pB pR bR bB pB pR bB bR pB pR bR bB pB pR"
        );
        assert_eq!(
            seq(Mode::Chaos, 5, 5, Team::Red),
            "bR bB pR pB bB bR pB pR bR bB pB pR bB bR pR pB bB bR pB pR"
        );
        assert_eq!(
            seq(Mode::SimpleDraft, 5, 5, Team::Red),
            "pR pB pB pR pR pB pB pR pR pB"
        );
    }

    #[test]
    fn chaos_needs_equal_teams_from_two_to_five_and_the_full_roster() {
        let (kind, text) = fault(Mode::Chaos.build_sequence(3, 2, Team::Red).map(|_| ()));
        assert_eq!(kind, Fault::InvalidPhase);
        assert_eq!(text, "Chaos Draft requires equal teams; got 3 vs 2");
        let (_, text) = fault(Mode::Chaos.build_sequence(1, 1, Team::Red).map(|_| ()));
        assert_eq!(text, "Chaos Draft supports 2v2 through 5v5; got 1v1");
        let (_, text) = fault(
            Mode::Chaos
                .hero_pool(&heroes(11), 2, 2, &mut rng())
                .map(|_| ()),
        );
        assert_eq!(
            text,
            "Chaos Draft needs 12 heroes for 2v2, but only 11 are available"
        );
        let pool = Mode::Chaos
            .hero_pool(&heroes(30), 2, 2, &mut rng())
            .unwrap();
        assert_eq!(pool.len(), 12);
        let again = Mode::Chaos
            .hero_pool(&heroes(30), 2, 2, &mut rng())
            .unwrap();
        assert_eq!(pool, again, "the same seed, the same draw");
        // 3 stars and chaos do not go together, at creation and in the lobby.
        let created = Draft::new("x".into(), 0.0, new_draft(Mode::Chaos, 3));
        assert_eq!(
            fault(created.map(|_| ())),
            (
                Fault::ChaosNeedsFullRoster,
                "Chaos Draft needs the full hero roster; set max_hero_stars to 4".into()
            )
        );
    }

    #[test]
    fn captains_follow_the_first_member_and_move_with_set_captain() {
        let mut d = lobby(Mode::SequentialBanPick, 2, 2);
        let captains =
            |d: &Draft| -> Vec<bool> { d.players.iter().map(|p| p.is_captain).collect() };
        assert_eq!(captains(&d), [true, false, true, false]);
        d.set_captain("p2").unwrap();
        assert_eq!(captains(&d), [false, true, true, false]);
        // The captain who leaves the team gives up the role to the first one left.
        d.leave_team("p2").unwrap();
        assert_eq!(captains(&d), [true, false, true, false]);
        d.set_team("p2", Team::Red).unwrap();
        assert_eq!(captains(&d), [true, false, true, false]);
        assert_eq!(
            fault(d.set_captain("p9")),
            (Fault::PlayerNotFound, "Player 'p9' not found".into())
        );
        d.leave_team("p4").unwrap();
        assert_eq!(
            fault(d.set_captain("p4")),
            (
                Fault::InvalidTeam,
                "Player must be on a team to be captain".into()
            )
        );
    }

    #[test]
    fn randomizing_splits_evenly_and_a_lone_player_is_blue() {
        let mut d = lobby(Mode::SequentialBanPick, 0, 0);
        d.randomize_teams(&mut rng()).unwrap();
        assert_eq!(d.players[0].team, Some(Team::Blue));
        let mut five = lobby(Mode::SequentialBanPick, 0, 0);
        for i in 0..4 {
            five.join(format!("J{i}")).unwrap();
        }
        five.randomize_teams(&mut rng()).unwrap();
        let red = five.members(Team::Red).count();
        assert_eq!((red, five.members(Team::Blue).count()), (2, 3));
        for team in [Team::Red, Team::Blue] {
            assert_eq!(five.members(team).filter(|p| p.is_captain).count(), 1);
        }
    }

    #[test]
    fn a_refused_start_keeps_what_the_python_keeps() {
        // Chaos with 3 against 2: Python already wrote the sizes when the mode refuses.
        let mut d = lobby(Mode::Chaos, 3, 2);
        let (kind, text) = fault(d.start(&heroes(30), &mut rng()));
        assert_eq!(kind, Fault::InvalidPhase);
        assert_eq!(text, "Chaos Draft requires equal teams; got 3 vs 2");
        assert_eq!((d.status, d.red_size, d.blue_size), (Status::Lobby, 3, 2));
        assert!(d.hero_pool.is_empty() && d.sequence.is_empty() && d.first_team.is_none());
        // Few heroes: the list, the coin and the sequence stay.
        let mut small = lobby(Mode::SequentialBanPick, 2, 2);
        let (_, text) = fault(small.start(&heroes(5), &mut rng()));
        assert_eq!(
            text,
            "Only 5 heroes at \u{2264}4\u{2605}, but this draft needs 8 (bans + picks). \
             Raise the star cap or use fewer players/bans."
        );
        assert_eq!(small.status, Status::Lobby);
        assert_eq!((small.hero_pool.len(), small.sequence.len()), (5, 8));
        assert!(small.first_team.is_some());
        // Team with no humans, with no captain and unbalanced.
        let mut empty = lobby(Mode::SimpleDraft, 2, 0);
        assert_eq!(
            fault(empty.start(&heroes(9), &mut rng())).1,
            "Team BLUE has no players"
        );
        let mut uneven = lobby(Mode::SimpleDraft, 3, 1);
        assert_eq!(
            fault(uneven.start(&heroes(9), &mut rng())).1,
            "Teams must be balanced (size difference <= 1); got 3 vs 1"
        );
        let mut headless = lobby(Mode::SimpleDraft, 1, 1);
        headless.players[1].is_captain = false;
        assert_eq!(
            fault(headless.start(&heroes(9), &mut rng())).1,
            "Team BLUE has no captain"
        );
    }

    #[test]
    fn a_full_draft_runs_from_the_lobby_to_the_claims() {
        let mut d = lobby(Mode::SequentialBanPick, 2, 2);
        d.start(&heroes(12), &mut rng()).unwrap();
        assert_eq!(d.status, Status::Drafting);
        let first = d.first_team.unwrap();
        let captain = |d: &Draft, team: Team| -> String {
            d.members(team).find(|p| p.is_captain).unwrap().id.clone()
        };
        // Whoever is not the current captain, or a hero that does not exist or already left, is refused.
        let other = captain(&d, first.other());
        assert_eq!(
            fault(d.apply_action(&other, "H00")).1,
            format!("Only team {}'s captain may act on this step", first.name())
        );
        let mine = captain(&d, first);
        assert_eq!(
            fault(d.apply_action(&mine, "Fulano")),
            (
                Fault::HeroUnavailable,
                "Hero 'Fulano' is not available".into()
            )
        );
        assert_eq!(
            fault(d.claim_hero(&mine, "H00")).1,
            "Expected draft phase CLAIMING, but draft is DRAFTING"
        );
        for step in d.sequence.clone() {
            let who = captain(&d, step.team);
            let hero = d.available_heroes()[0].to_string();
            d.apply_action(&who, &hero).unwrap();
            assert_eq!(d.status == Status::Claiming, step.index + 1 == 8);
        }
        assert_eq!(
            (
                d.bans[0].len(),
                d.bans[1].len(),
                d.picks[0].len(),
                d.picks[1].len()
            ),
            (2, 2, 2, 2)
        );
        assert!(!d.is_ready_to_create_game());
        // Each player takes a hero from their own team, and two do not take the same one.
        let red_pick = d.picks[0][0].clone();
        let blue_pick = d.picks[1][0].clone();
        assert_eq!(
            fault(d.claim_hero("p1", &blue_pick)).1,
            format!("Hero '{blue_pick}' was not drafted by your team")
        );
        d.claim_hero("p1", &red_pick).unwrap();
        assert_eq!(
            fault(d.claim_hero("p2", &red_pick)).1,
            format!("Hero '{red_pick}' already claimed")
        );
        d.claim_hero("p1", &red_pick).unwrap();
        d.claim_hero("p2", &d.picks[0][1].clone()).unwrap();
        d.claim_hero("p3", &blue_pick).unwrap();
        assert!(!d.is_ready_to_create_game());
        d.claim_hero("p4", &d.picks[1][1].clone()).unwrap();
        assert!(d.is_ready_to_create_game());
        let (red, blue) = d.team_hero_lists();
        assert_eq!((red.len(), blue.len()), (2, 2));
        assert_eq!(red[0], red_pick);
    }

    #[test]
    fn lobby_spectators_do_not_hold_the_game_back() {
        let mut d = lobby(Mode::SimpleDraft, 1, 1);
        d.join("Plateia".into()).unwrap();
        d.start(&heroes(9), &mut rng()).unwrap();
        for step in d.sequence.clone() {
            let who = d.members(step.team).next().unwrap().id.clone();
            let hero = d.available_heroes()[0].to_string();
            d.apply_action(&who, &hero).unwrap();
        }
        assert_eq!(d.status, Status::Claiming);
        let (red, blue) = (d.picks[0][0].clone(), d.picks[1][0].clone());
        d.claim_hero("p1", &red).unwrap();
        d.claim_hero("p2", &blue).unwrap();
        assert!(d.is_ready_to_create_game(), "p3 is on no team");
        assert_eq!(
            fault(d.claim_hero("p3", &red)),
            (Fault::InvalidTeam, "Player has no team".into())
        );
    }

    #[test]
    fn the_lobby_holds_ten_and_only_in_the_lobby() {
        let mut d = lobby(Mode::SequentialBanPick, 0, 0);
        for i in 0..9 {
            d.join(format!("J{i}")).unwrap();
        }
        assert_eq!(
            fault(d.join("Eleventh".into()).map(|_| ())),
            (Fault::Full, "Lobby is full (10 players max)".into())
        );
        d.set_team("p1", Team::Red).unwrap();
        d.set_team("p2", Team::Blue).unwrap();
        d.start(&heroes(12), &mut rng()).unwrap();
        assert_eq!(
            fault(d.join("Late".into()).map(|_| ())),
            (
                Fault::InvalidPhase,
                "Expected draft phase LOBBY, but draft is DRAFTING".into()
            )
        );
        assert_eq!(fault(d.set_team("p1", Team::Blue)).0, Fault::InvalidPhase);
        assert_eq!(
            fault(d.update_settings(Settings {
                map_name: None,
                game_type: None,
                mode: None,
                cheats: None,
                max_hero_stars: None,
                time_control: Change::Keep,
            }))
            .0,
            Fault::InvalidPhase
        );
    }

    /// `tests/draft/test_per_player_modes.py`: 2 against 3, and `p6` on no team.
    fn dealt(mode: Mode, roster: usize) -> (Draft, Res) {
        let mut d = lobby(mode, 2, 3);
        d.join("Zed".into()).unwrap();
        let result = d.start(&heroes(roster), &mut rng());
        (d, result)
    }

    fn claimed(d: &Draft) -> Vec<Option<&str>> {
        d.players
            .iter()
            .map(|p| p.claimed_hero.as_deref())
            .collect()
    }

    #[test]
    fn all_random_deals_one_distinct_hero_to_each_seated_player() {
        let (d, result) = dealt(Mode::AllRandom, 32);
        result.unwrap();
        let mut heroes: Vec<&str> = claimed(&d)[..5].iter().map(|h| h.unwrap()).collect();
        heroes.sort_unstable();
        heroes.dedup();
        assert_eq!(heroes.len(), 5);
        assert_eq!(claimed(&d)[5], None);
        assert!(d.is_ready_to_create_game());
        assert!(d.hero_pool.is_empty() && d.sequence.is_empty() && d.first_team.is_none());
        assert!(d.offers.is_empty());
    }

    #[test]
    fn single_draft_deals_three_distinct_heroes_to_each_seated_player() {
        let (d, result) = dealt(Mode::SingleDraft, 32);
        result.unwrap();
        assert_eq!(d.status, Status::Drafting);
        let who: Vec<&str> = d.offers.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(who, ["p1", "p2", "p3", "p4", "p5"]);
        let mut all: Vec<&String> = d.offers.iter().flat_map(|(_, hand)| hand).collect();
        all.sort_unstable();
        all.dedup();
        assert_eq!(all.len(), 15);
        assert!(d.offers.iter().all(|(_, hand)| hand.len() == 3));
        assert!(d.hero_pool.is_empty() && d.sequence.is_empty() && d.first_team.is_none());
    }

    #[test]
    fn single_draft_picks_come_from_your_own_hand_and_may_change() {
        let (mut d, result) = dealt(Mode::SingleDraft, 32);
        result.unwrap();
        let hands: Vec<Vec<String>> = d.offers.iter().map(|(_, hand)| hand.clone()).collect();
        assert_eq!(
            fault(d.apply_action("p1", &hands[1][0])),
            (
                Fault::HeroUnavailable,
                format!("Hero '{}' was not dealt to you", hands[1][0])
            )
        );
        // An unassigned player was dealt nothing.
        assert_eq!(
            fault(d.apply_action("p6", &hands[0][0])).0,
            Fault::HeroUnavailable
        );
        assert_eq!(
            fault(d.apply_action("p9", &hands[0][0])).0,
            Fault::PlayerNotFound
        );
        d.apply_action("p1", &hands[0][0]).unwrap();
        d.apply_action("p1", &hands[0][2]).unwrap();
        assert_eq!(claimed(&d)[0], Some(hands[0][2].as_str()));
        assert!(!d.is_ready_to_create_game());
        for (seat, hand) in hands.iter().enumerate().skip(1) {
            assert_eq!(d.status, Status::Drafting);
            d.apply_action(&format!("p{}", seat + 1), &hand[0]).unwrap();
        }
        assert!(d.is_ready_to_create_game());
        let (red, blue) = d.team_hero_lists();
        assert_eq!((red.len(), blue.len()), (2, 3));
        assert_eq!(
            fault(d.apply_action("p1", &hands[0][0])).1,
            "Expected draft phase DRAFTING, but draft is CLAIMING"
        );
        assert_eq!(
            fault(d.claim_hero("p1", &hands[0][0])),
            (
                Fault::HeroNotClaimable,
                format!("Hero '{}' was not drafted by your team", hands[0][0])
            )
        );
    }

    #[test]
    fn a_roster_too_small_to_deal_is_refused_and_leaves_the_lobby() {
        for (mode, needed, each) in [(Mode::AllRandom, 5, 1), (Mode::SingleDraft, 15, 3)] {
            let (d, result) = dealt(mode, needed - 1);
            assert_eq!(
                fault(result),
                (
                    Fault::InvalidPhase,
                    format!(
                        "Only {} heroes at \u{2264}4\u{2605}, but dealing {each} to each of 5 players \
                         needs {needed}. Raise the star cap.",
                        needed - 1
                    )
                )
            );
            assert_eq!(d.status, Status::Lobby);
            assert!(d.offers.is_empty() && claimed(&d).iter().all(Option::is_none));
            dealt(mode, needed).1.unwrap();
        }
    }

    #[test]
    fn hands_and_picks_are_secret_while_single_draft_is_drafting() {
        let (mut d, result) = dealt(Mode::SingleDraft, 32);
        result.unwrap();
        let hands: Vec<Vec<String>> = d.offers.iter().map(|(_, hand)| hand.clone()).collect();
        d.apply_action("p1", &hands[0][1]).unwrap();
        d.apply_action("p2", &hands[1][1]).unwrap();
        for me in [Some("p1"), Some("p2"), Some("p6"), None] {
            let view = d.view_json(me);
            let seen: Vec<&str> = view["offers"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            let own: Vec<&str> = me.filter(|id| *id != "p6").into_iter().collect();
            assert_eq!(seen, own, "{me:?}");
            for p in view["players"].as_array().unwrap() {
                let picked = !p["claimed_hero"].is_null();
                let mine = p["id"].as_str() == me && me != Some("p6");
                assert_eq!(picked, mine, "{me:?} sees {p}");
            }
            // Nobody else's hand is anywhere in the text.
            let text = view.to_string();
            for (seat, hand) in hands.iter().enumerate() {
                if me != Some(format!("p{}", seat + 1).as_str()) {
                    assert!(hand.iter().all(|h| !text.contains(h.as_str())), "{me:?}");
                }
            }
        }
        // Everything is revealed once the picks are in.
        for (seat, hand) in hands.iter().enumerate().skip(2) {
            d.apply_action(&format!("p{}", seat + 1), &hand[0]).unwrap();
        }
        let view = d.view_json(None);
        assert_eq!(view["offers"].as_object().unwrap().len(), 5);
        assert_eq!(view["players"][0]["claimed_hero"], hands[0][1].as_str());
    }

    #[test]
    fn settings_change_what_is_given_and_a_refused_combination_changes_nothing() {
        let mut d = lobby(Mode::SequentialBanPick, 1, 1);
        let keep = |mode, stars| Settings {
            map_name: None,
            game_type: None,
            mode,
            cheats: None,
            max_hero_stars: stars,
            time_control: Change::Keep,
        };
        assert_eq!(
            fault(d.update_settings(keep(Some(Mode::Chaos), Some(3)))),
            (
                Fault::ChaosNeedsFullRoster,
                "Chaos Draft needs the full hero roster; set max_hero_stars to 4".into()
            )
        );
        assert_eq!((d.mode, d.max_hero_stars), (Mode::SequentialBanPick, 4));
        d.update_settings(Settings {
            map_name: Some("vexing_cliffs".into()),
            game_type: Some(GameType::Quick),
            mode: Some(Mode::Chaos),
            cheats: Some(true),
            max_hero_stars: None,
            time_control: Change::Set(None),
        })
        .unwrap();
        assert_eq!(
            (d.map_name.as_str(), d.game_type, d.mode, d.cheats),
            ("vexing_cliffs", GameType::Quick, Mode::Chaos, true)
        );
        assert_eq!(
            fault(d.update_settings(keep(None, Some(2)))).0,
            Fault::ChaosNeedsFullRoster
        );
        d.update_settings(keep(Some(Mode::SimpleDraft), Some(2)))
            .unwrap();
        assert_eq!(d.max_hero_stars, 2);
    }

    #[test]
    fn the_json_has_the_keys_of_model_dump_in_order() {
        let d = lobby(Mode::SequentialBanPick, 1, 1);
        let json = d.to_json();
        let keys: Vec<&str> = json
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            [
                "draft_id",
                "status",
                "map_name",
                "game_type",
                "draft_mode",
                "cheats",
                "max_hero_stars",
                "time_control",
                "red_size",
                "blue_size",
                "players",
                "hero_pool",
                "offers",
                "sequence",
                "current_index",
                "bans",
                "picks",
                "first_team",
                "game_id",
                "created_at"
            ]
        );
        assert_eq!(
            d.players[0].to_json().to_string(),
            r#"{"id":"p1","display_name":"Ana","team":"RED","is_host":true,"is_captain":true,"claimed_hero":null}"#
        );
        assert_eq!(d.to_json()["bans"].to_string(), r#"{"RED":[],"BLUE":[]}"#);
    }
}
