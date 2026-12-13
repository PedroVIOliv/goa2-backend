//! The styles of the rule of thumb (`goa2_bot::Style`): every knob the rule of thumb lacked has a
//! small scene here where turning it flips the choice, and the presets do what their names say.
//!
//! The scenes are one hero against one hero (Arien, red, against Brogan, blue) on the Forgotten
//! Island with every unit taken off the board and a few put back where the scene wants them. The
//! legacy style (the rule of thumb before the card economy) is proved unchanged by the recorded games
//! (`guided.rs`, `free.rs`, `search.rs`); the knobs of the card economy have their scenes at the end.

use goa2::data::{Action, heroes};
use goa2::domain::board::{Hex, TileId};
use goa2::domain::state::{CardId, EntityId, Game, GameType, State};
use goa2::domain::wire::{Prompt, V};
use goa2::engine::context::{Key, Val};
use goa2::engine::steps::Step;
use goa2::engine::steps::selection::SelectStep;
use goa2::engine::{Base, Frame, OptionInfo, Player, ReqKind, Request, Sel, topology};
use goa2_bot::flanks::Flanks;
use goa2_bot::{Ask, Config, Style, Thumb};

const ARIEN: u8 = 0;
const BROGAN: u8 = 1;

/// Arien and Brogan with nobody on the board, and the red and blue minions in the order the game
/// made them.
struct Table {
    game: Game,
    st: State,
    arien: EntityId,
    brogan: EntityId,
    red: Vec<EntityId>,
    blue: Vec<EntityId>,
    zone: u8,
}

impl Table {
    fn new() -> Table {
        let heroes = heroes().expect("heroes");
        let (game, mut st) = goa2_bot::create(
            &heroes,
            "forgotten_island",
            &["Arien"],
            &["Brogan"],
            GameType::Long,
            1,
        )
        .expect("game");
        st.events.numbers = true;
        let on_board: Vec<EntityId> = (0..st.pos.len() as EntityId)
            .filter(|&e| st.pos[e as usize].is_some())
            .collect();
        for e in on_board {
            st.remove(e);
        }
        let zone = st.battle_zones[0];
        Table {
            arien: st.hero_entity(ARIEN),
            brogan: st.hero_entity(BROGAN),
            red: st.minions[0].to_vec(),
            blue: st.minions[1].to_vec(),
            game,
            st,
            zone,
        }
    }

    fn hex(&self, t: TileId) -> Hex {
        self.game.board.tile(t).hex
    }

    fn distance(&self, a: TileId, b: TileId) -> i32 {
        topology::distance(&self.game, &self.st, self.hex(a), self.hex(b), &[])
    }

    /// The free tiles of the battle zone at distance `d` from `from`, in tile order.
    fn at_distance(&self, from: TileId, d: i32) -> Vec<TileId> {
        self.game.board.zones[self.zone as usize]
            .tiles
            .iter()
            .copied()
            .filter(|&t| {
                self.st.occupant[t as usize].is_none()
                    && !self.game.board.tile(t).terrain
                    && self.distance(from, t) == d
            })
            .collect()
    }

    fn put(&mut self, e: EntityId, t: TileId) {
        self.st.place(e, t);
    }

    /// A free tile of the battle zone at distance `d` from `from` (the first one).
    fn put_near(&mut self, e: EntityId, from: TileId, d: i32) -> TileId {
        let t = *self
            .at_distance(from, d)
            .first()
            .expect("a tile at that distance");
        self.put(e, t);
        t
    }

    fn pos(&self, e: EntityId) -> TileId {
        self.st.pos[e as usize].expect("on the board")
    }

    fn card(&self, id: &str) -> CardId {
        self.game
            .cards
            .iter()
            .position(|c| c.id == id)
            .unwrap_or_else(|| panic!("no card {id}")) as CardId
    }

    /// The scores the rule of thumb gives the options of `req`, answering as Arien.
    fn option_scores(&self, req: &Request, style: Style) -> Vec<f64> {
        let mut thumb = Thumb::new(&self.game, 7, Config::production()).with_style(style);
        let mut scores = Vec::new();
        let ask = Ask {
            request: req,
            owned: &[ARIEN],
            owner: ARIEN,
        };
        thumb
            .answer_scored(&self.game, &self.st, &ask, Some(&mut scores))
            .expect("an answer");
        scores.into_iter().map(|s| s.expect("a score")).collect()
    }

    fn unit_request(&self, options: &[EntityId]) -> Request {
        Request::new(
            ReqKind::SelectUnit,
            Player::Hero(ARIEN),
            Prompt::new("Select target"),
            options.iter().map(|&e| Sel::Entity(e)).collect(),
        )
    }

    fn tile_request(&self, options: &[TileId]) -> Request {
        Request::new(
            ReqKind::SelectHex,
            Player::Hero(ARIEN),
            Prompt::new("Select tile"),
            options.iter().map(|&t| Sel::Hex(self.hex(t))).collect(),
        )
    }

    /// The scores of Arien's cards in `hand`, in the order of `hand`.
    fn card_scores(&mut self, hand: &[&str], style: Style) -> Vec<f64> {
        let cards: Vec<CardId> = hand.iter().map(|id| self.card(id)).collect();
        self.st.heroes[ARIEN as usize].hand = cards;
        let mut thumb = Thumb::new(&self.game, 7, Config::production()).with_style(style);
        let mut out = Vec::new();
        thumb.score_hand(&self.game, &self.st, ARIEN, &mut out);
        out
    }
}

/// The index of the best score; the first on a tie.
fn best(scores: &[f64]) -> usize {
    scores
        .iter()
        .enumerate()
        .fold(0, |b, (i, &s)| if s > scores[b] { i } else { b })
}

/// Arien next to Brogan and a Brogan minion, all three in the battle zone, with `left` blue minions
/// in the zone in all (and one red one, so the wave could be pushed). Returns the table and the
/// minion that is adjacent to Arien.
fn target_scene(left: usize) -> (Table, EntityId) {
    let mut t = Table::new();
    let tile = t.game.board.zones[t.zone as usize].tiles[0];
    let me = t.arien;
    t.put(me, tile);
    let brogan = t.brogan;
    t.put_near(brogan, tile, 1);
    let blue = t.blue.clone();
    let minion = blue[0];
    t.put_near(minion, tile, 1);
    for &m in &blue[1..left] {
        t.put_near(m, tile, 3);
    }
    let red = t.red[0];
    t.put_near(red, tile, 2);
    (t, minion)
}

#[test]
fn hero_and_minion_targets_have_their_own_weights() {
    let (t, minion) = target_scene(1);
    let req = t.unit_request(&[t.brogan, minion]);
    let plain = t.option_scores(&req, Style::legacy());
    assert_eq!(
        plain[0], plain[1],
        "the rule of thumb as it was: both are 10 and 2"
    );
    let minion_first = t.option_scores(
        &req,
        Style {
            minion_target: 13.0,
            ..Style::legacy()
        },
    );
    assert!(minion_first[1] > minion_first[0]);
    let hero_first = t.option_scores(
        &req,
        Style {
            hero_target: 13.0,
            ..Style::legacy()
        },
    );
    assert!(hero_first[0] > hero_first[1]);
    let battle = t.option_scores(
        &req,
        Style {
            battle_bonus: 5.0,
            ..Style::legacy()
        },
    );
    assert_eq!(battle[0], battle[1]);
    assert_eq!(battle[0], plain[0] + 3.0);
}

/// The last enemy minion in the battle zone is the push: it is worth more as fewer are left.
#[test]
fn the_wave_makes_the_last_enemy_minion_worth_more() {
    let hero_ahead = Style {
        hero_target: 11.0,
        ..Style::legacy()
    };
    let pusher = Style {
        wave_target: 4.0,
        ..hero_ahead
    };
    let (t, last) = target_scene(1);
    let req = t.unit_request(&[t.brogan, last]);
    let before = t.option_scores(&req, hero_ahead);
    assert!(before[0] > before[1], "the hero is worth 11, the minion 10");
    let after = t.option_scores(&req, pusher);
    assert!(after[1] > after[0], "one minion left: 4 more, the push");
    assert_eq!(after[1], before[1] + 4.0);

    let (t, one_of_five) = target_scene(5);
    let req = t.unit_request(&[t.brogan, one_of_five]);
    let after = t.option_scores(&req, pusher);
    assert!(after[0] > after[1], "five left: 4/5 more is not enough");
    assert_eq!(after[1], before[1] + 0.8);

    // Nothing to push when the team has no minion left in the zone.
    let (mut t, last) = target_scene(1);
    let red = t.red[0];
    t.st.remove(red);
    let req = t.unit_request(&[t.brogan, last]);
    let after = t.option_scores(&req, pusher);
    assert!(after[0] > after[1]);
}

/// Two tiles in the battle zone: one next to the enemy hero, one next to (or near) the enemy minion.
fn tile_scene() -> (Table, TileId, TileId, EntityId) {
    let mut t = Table::new();
    let zone = t.game.board.zones[t.zone as usize].tiles.clone();
    // The two zone tiles farthest apart: the hero at one end, the minion at the other.
    let (mut far, mut apart) = ((zone[0], zone[0]), 0);
    for &a in &zone {
        for &b in &zone {
            let d = t.distance(a, b);
            if d > apart && d < 100 {
                (far, apart) = ((a, b), d);
            }
        }
    }
    assert!(apart >= 5, "the zone is wide enough");
    let (hero_tile, minion_tile) = far;
    let brogan = t.brogan;
    t.put(brogan, hero_tile);
    let minion = t.blue[0];
    t.put(minion, minion_tile);
    let red = t.red[0];
    t.put_near(red, minion_tile, 2);
    let next_to_hero = t.at_distance(hero_tile, 1)[0];
    let next_to_minion = t.at_distance(minion_tile, 1)[0];
    (t, next_to_hero, next_to_minion, minion)
}

#[test]
fn the_approach_to_heroes_and_to_minions_have_their_own_weights() {
    let (t, a, b, _) = tile_scene();
    let req = t.tile_request(&[a, b]);
    let plain = t.option_scores(&req, Style::legacy());
    assert_eq!(
        plain[0], plain[1],
        "next to a hero or next to a minion: the same pull"
    );
    let farmer = t.option_scores(
        &req,
        Style {
            approach_minion: 3.0,
            ..Style::legacy()
        },
    );
    assert!(farmer[1] > farmer[0]);
    let hunter = t.option_scores(
        &req,
        Style {
            approach_hero: 3.0,
            ..Style::legacy()
        },
    );
    assert!(hunter[0] > hunter[1]);
}

#[test]
fn the_wave_pulls_toward_the_minions_in_the_battle_zone() {
    let (mut t, next_to_hero, _, minion) = tile_scene();
    // A tile two steps from the minion instead of one: a little less pull than next to the hero.
    let minion_tile = t.pos(minion);
    let two_from_minion = t
        .at_distance(minion_tile, 2)
        .into_iter()
        .find(|&c| t.distance(c, next_to_hero) > 2)
        .expect("a tile two from the minion");
    let req = t.tile_request(&[next_to_hero, two_from_minion]);
    let plain = t.option_scores(&req, Style::legacy());
    assert!(plain[0] > plain[1]);
    let pusher = t.option_scores(
        &req,
        Style {
            wave_position: 5.0,
            ..Style::legacy()
        },
    );
    assert!(pusher[1] > pusher[0]);
    // With the team's last minion gone from the zone there is no wave to push.
    let red = t.red[0];
    t.st.remove(red);
    let alone = t.option_scores(
        &req,
        Style {
            wave_position: 5.0,
            ..Style::legacy()
        },
    );
    assert!(alone[0] > alone[1]);
}

#[test]
fn the_attack_premium_and_what_it_hits_choose_the_card() {
    // Brogan next to Arien, no minion: an attack against a skill.
    let mut t = Table::new();
    let tile = t.game.board.zones[t.zone as usize].tiles[0];
    let me = t.arien;
    t.put(me, tile);
    let brogan = t.brogan;
    t.put_near(brogan, tile, 1);
    let hand = ["dangerous_current", "liquid_leap"];
    let plain = t.card_scores(&hand, Style::legacy());
    assert_eq!(best(&plain), 0, "anything in range is attacked");
    let tame = t.card_scores(
        &hand,
        Style {
            attack_premium: -10.0,
            ..Style::legacy()
        },
    );
    assert_eq!(best(&tame), 1);
    let shy = t.card_scores(
        &hand,
        Style {
            attack_hero_bonus: -20.0,
            ..Style::legacy()
        },
    );
    assert_eq!(best(&shy), 1, "an attack that can only hit a hero loses");
    let keen = t.card_scores(
        &hand,
        Style {
            attack_premium: -10.0,
            attack_hero_bonus: 20.0,
            ..Style::legacy()
        },
    );
    assert_eq!(best(&keen), 0);
    // The minion bonus does nothing with only a hero in range.
    let blind = t.card_scores(
        &hand,
        Style {
            attack_minion_bonus: -20.0,
            ..Style::legacy()
        },
    );
    assert_eq!(blind, plain);
}

/// Arien alone at the first tile of the zone with an enemy minion `d` tiles away and Brogan far
/// from both; `next_to_it` puts Brogan next to the minion.
fn farm_scene(next_to_it: bool) -> Table {
    let mut t = Table::new();
    let tile = t.game.board.zones[t.zone as usize].tiles[0];
    let me = t.arien;
    t.put(me, tile);
    let minion = t.blue[0];
    let at = t.put_near(minion, tile, 3);
    let brogan = t.brogan;
    if next_to_it {
        t.put_near(brogan, at, 1);
    } else {
        let far = t
            .at_distance(tile, 6)
            .into_iter()
            .find(|&c| t.distance(c, at) > 2)
            .expect("a tile far from both");
        t.put(brogan, far);
    }
    t
}

#[test]
fn the_attack_bonus_for_minions_needs_a_minion_in_range() {
    let mut t = Table::new();
    let tile = t.game.board.zones[t.zone as usize].tiles[0];
    let me = t.arien;
    t.put(me, tile);
    let minion = t.blue[0];
    t.put_near(minion, tile, 1);
    let brogan = t.brogan;
    let far = t.at_distance(tile, 6)[0];
    t.put(brogan, far);
    let hand = ["dangerous_current", "liquid_leap"];
    let tame = Style {
        attack_premium: -10.0,
        ..Style::legacy()
    };
    assert_eq!(
        best(&t.card_scores(&hand, tame)),
        1,
        "a tame attack loses to a skill"
    );
    let farmer = Style {
        attack_minion_bonus: 20.0,
        ..tame
    };
    assert_eq!(
        best(&t.card_scores(&hand, farmer)),
        0,
        "but not when it can hit a minion"
    );
    // Nothing but the hero in range: the same bonus does nothing.
    let hero_only = Style {
        attack_hero_bonus: 0.0,
        ..farmer
    };
    let mut near_hero = Table::new();
    let tile = near_hero.game.board.zones[near_hero.zone as usize].tiles[0];
    let me = near_hero.arien;
    near_hero.put(me, tile);
    let brogan = near_hero.brogan;
    near_hero.put_near(brogan, tile, 1);
    assert_eq!(best(&near_hero.card_scores(&hand, hero_only)), 1);
}

#[test]
fn a_walk_to_a_minion_away_from_the_heroes_scores_more() {
    let hand = ["aspiring_duelist", "liquid_leap"];
    let skill_first = Style {
        skill_score: 8.0,
        ..Style::legacy()
    };
    let walker = Style {
        minion_walk: 3.0,
        ..skill_first
    };
    let t = farm_scene(false);
    let mut t = t;
    assert_eq!(
        best(&t.card_scores(&hand, skill_first)),
        1,
        "the skill wins a plain walk"
    );
    assert_eq!(
        best(&t.card_scores(&hand, walker)),
        0,
        "a free minion makes the walk worth it"
    );
    // A hero next to the minion: nothing to farm there.
    let mut guarded = farm_scene(true);
    assert_eq!(best(&guarded.card_scores(&hand, walker)), 1);
}

#[test]
fn the_best_defenders_stay_in_hand() {
    // Two attacks the plain scores rate alike (the first wins the tie); the first defends three
    // times as well as the second.
    let mut t = Table::new();
    let tile = t.game.board.zones[t.zone as usize].tiles[0];
    let me = t.arien;
    t.put(me, tile);
    let brogan = t.brogan;
    t.put_near(brogan, tile, 1);
    let hand = ["dangerous_current", "noble_blade"];
    let plain = t.card_scores(&hand, Style::legacy());
    assert_eq!(plain[0], plain[1]);
    assert_eq!(best(&plain), 0);
    let careful = t.card_scores(
        &hand,
        Style {
            keep_defense: 1.0,
            ..Style::legacy()
        },
    );
    // Dangerous Current defends for 6, Noble Blade for 2: each point costs a point.
    assert_eq!(careful[0], plain[0] - 6.0);
    assert_eq!(careful[1], plain[1] - 2.0);
    assert_eq!(best(&careful), 1, "the better defender stays in hand");
}

#[test]
fn the_presets_play_the_way_their_names_say() {
    // The farmer hits the minion where the brawler weighs the hero and the minion the same.
    let (t, minion) = target_scene(1);
    let req = t.unit_request(&[t.brogan, minion]);
    let brawler = t.option_scores(&req, Style::brawler());
    assert_eq!(brawler[0], brawler[1]);
    let farmer = t.option_scores(&req, Style::farmer());
    assert!(farmer[1] > farmer[0]);
    // So does the pusher, and more so with the last minion of the zone.
    let pusher = t.option_scores(&req, Style::pusher());
    assert!(pusher[1] > pusher[0]);
    // The farmer walks to a free minion where the brawler hits the hero in front of it.
    let mut t = Table::new();
    let tile = t.game.board.zones[t.zone as usize].tiles[0];
    let me = t.arien;
    t.put(me, tile);
    let brogan = t.brogan;
    t.put_near(brogan, tile, 1);
    let minion = t.blue[0];
    let far = t
        .at_distance(tile, 4)
        .into_iter()
        .find(|&c| t.distance(c, t.pos(t.brogan)) > 2)
        .expect("a tile for the minion");
    t.put(minion, far);
    // The card walks (its secondary movement) instead of attacking the hero in front of it.
    let action_of = |t: &Table, style: Style| {
        let card = t.card("dangerous_current");
        let mut thumb = Thumb::new(&t.game, 7, Config::production()).with_style(style);
        let scored = thumb.card_actions(&t.game, &t.st, ARIEN, card);
        scored
            .iter()
            .fold(None, |best: Option<&goa2_bot::Scored>, s| {
                best.filter(|b| b.score >= s.score).or(Some(s))
            })
            .expect("an action")
            .action
    };
    assert_eq!(action_of(&t, Style::brawler()), goa2::data::Action::Attack);
    assert_eq!(action_of(&t, Style::farmer()), goa2::data::Action::Movement);
    // The cautious one keeps the better defender in hand and fears being hit more.
    // (The brawler as it was: the card economy also keeps the better defender when Brogan is next to Arien.)
    let (careful, brawler) = (Style::cautious(), Style::legacy());
    assert!(careful.exposure > brawler.exposure && careful.keep_defense > brawler.keep_defense);
    let hand = ["dangerous_current", "noble_blade"];
    let (plain, careful) = (t.card_scores(&hand, brawler), t.card_scores(&hand, careful));
    assert_eq!(best(&plain), 0);
    assert_eq!(best(&careful), 1);
}

/// Arien at the first tile of the zone and Brogan `d` tiles away, nobody else on the board.
fn economy_scene(d: i32) -> Table {
    let mut t = Table::new();
    let tile = t.game.board.zones[t.zone as usize].tiles[0];
    let me = t.arien;
    t.put(me, tile);
    let brogan = t.brogan;
    t.put_near(brogan, tile, d);
    t
}

/// The same scores up to the rounding of the subtraction.
fn assert_close(got: &[f64], want: &[f64]) {
    assert!(
        got.len() == want.len() && got.iter().zip(want).all(|(g, w)| (g - w).abs() < 1e-9),
        "{got:?} against {want:?}"
    );
}

/// What the knobs under test add to each card of `hand`: the scores with them minus the old ones.
fn change(t: &mut Table, hand: &[&str], style: Style) -> Vec<f64> {
    let old = t.card_scores(hand, Style::legacy());
    let new = t.card_scores(hand, style);
    new.iter().zip(&old).map(|(n, o)| n - o).collect()
}

#[test]
fn a_move_loses_the_hexes_it_falls_short_of() {
    let gain = Style {
        move_gain: 1.0,
        ..Style::legacy()
    };
    // Far from the enemy hero the way worth walking is four hexes: the gold card moves one, the
    // blue one three, the red one four; the silver card does not move.
    let mut t = economy_scene(7);
    let hand = [
        "noble_blade",
        "aspiring_duelist",
        "dangerous_current",
        "spell_break",
    ];
    let more = change(&mut t, &hand, gain);
    assert_close(&more, &[-3.0, -1.0, 0.0, 0.0]);
    // With the enemy two tiles away the way worth walking is one hex, and every card goes that far.
    let mut t = economy_scene(2);
    let more = change(&mut t, &["noble_blade", "aspiring_duelist"], gain);
    assert_close(&more, &[0.0, 0.0]);
}

#[test]
fn a_card_with_an_attack_is_kept_for_a_later_turn_and_the_gold_card_more() {
    let keep = Style {
        keep_attack: 1.5,
        keep_gold: 1.0,
        ..Style::legacy()
    };
    // Nobody in reach: the gold and the red card have no target to attack. The silver and the green
    // card are not attacks. The whole cost on turn 1, then 2/3, 1/3 and nothing.
    let mut t = economy_scene(7);
    let hand = [
        "noble_blade",
        "dangerous_current",
        "spell_break",
        "liquid_leap",
        "aspiring_duelist",
    ];
    for (turn, spare) in [(1, 1.0), (2, 2.0 / 3.0), (3, 1.0 / 3.0), (4, 0.0)] {
        t.st.turn = turn;
        let more = change(&mut t, &hand, keep);
        for (m, whole) in more.iter().zip([-2.5, -1.5, 0.0, 0.0, 0.0]) {
            assert!((m - whole * spare).abs() < 1e-9, "turn {turn}: {more:?}");
        }
    }
    // With Brogan next to Arien the red card has a target: it is an attack, and it costs nothing.
    let mut t = economy_scene(1);
    assert_eq!(change(&mut t, &hand, keep)[1], 0.0);
}

#[test]
fn the_best_defender_stays_in_hand_when_an_enemy_hero_is_close() {
    let guard = Style {
        keep_guard: 1.0,
        ..Style::legacy()
    };
    // Close, spending the blue card (defense 5) leaves a best of 3: two points of defense, scaled
    // by the later turns of a three-card hand (two of the three).
    let hand = ["liquid_leap", "aspiring_duelist", "spell_break"];
    let mut t = economy_scene(2);
    let more = change(&mut t, &hand, guard);
    assert!((more[1] + 2.0 * 2.0 / 3.0).abs() < 1e-9, "{more:?}");
    assert_eq!((more[0], more[2]), (0.0, 0.0));
    // Far from every enemy hero it is free.
    let mut t = economy_scene(5);
    assert_eq!(change(&mut t, &hand, guard), [0.0; 3]);
}

#[test]
fn a_move_flees_an_enemy_hero_when_the_hand_does_not_defend_enough() {
    let flee = Style {
        flee: 1.0,
        ..Style::legacy()
    };
    // Next to Brogan with three cards and the blue one the only good defender: playing it leaves a
    // defense of 3, below the 5 the rule of thumb expects, so its three hexes are worth leaving.
    // The green card leaves the blue one's 5 in hand: no need to flee.
    let hand = ["liquid_leap", "aspiring_duelist", "spell_break"];
    let mut t = economy_scene(1);
    assert_close(&change(&mut t, &hand, flee), &[0.0, 3.0, 0.0]);
    // A hero that expects a weaker attack does not flee.
    let weak = Style {
        flee_threat: 3.0,
        ..flee
    };
    assert_eq!(change(&mut t, &hand, weak), [0.0; 3]);
    // Out of reach there is nothing to flee.
    let mut t = economy_scene(6);
    assert_eq!(change(&mut t, &hand, flee), [0.0; 3]);
}

// --- Where a hero goes: the bands of the battle zone and the jungle's pockets ----------------------

/// The scores of the options of `req` for hero `hero` at `st`, under `style`.
fn tile_scores_as(game: &Game, st: &State, hero: u8, req: &Request, style: Style) -> Vec<f64> {
    let mut st = st.clone();
    st.events.numbers = true;
    let mut thumb = Thumb::new(game, 7, Config::production()).with_style(style);
    let mut scores = Vec::new();
    let ask = Ask {
        request: req,
        owned: &[hero],
        owner: hero,
    };
    thumb
        .answer_scored(game, &st, &ask, Some(&mut scores))
        .expect("an answer");
    scores.into_iter().map(|s| s.expect("a score")).collect()
}

#[test]
fn a_jungle_pocket_loses_the_pocket_weight_and_nothing_else_does() {
    let mut t = Table::new();
    // Two tiles of the blue jungle: the far corner touches nothing outside the jungle, the next
    // one touches the battle zone. Brogan, the enemy, is on the red beach next to the corner.
    let [pocket, open, brogan_at] = [(-2, 4), (-1, 3), (-4, 4)]
        .map(|(q, r)| t.game.board.tile_at(Hex::new(q, r)).expect("a tile"));
    let brogan = t.brogan;
    t.put(brogan, brogan_at);
    let req = t.tile_request(&[pocket, open]);
    let old = t.option_scores(&req, Style::legacy());
    let new = t.option_scores(
        &req,
        Style {
            pocket: 3.5,
            ..Style::legacy()
        },
    );
    assert_close(&new, &[old[0] - 3.5, old[1]]);
    // The old rule of thumb liked the corner: it is the closer to the red side.
    assert!(old[0] > old[1], "{old:?}");
    assert!(new[0] < new[1], "{new:?}");
}

/// Three heroes a side at the start of round 1, Arien first. The red allies are Wuk and Misa.
fn trio() -> (Game, State) {
    let heroes = heroes().expect("heroes");
    goa2_bot::create(
        &heroes,
        "forgotten_island",
        &["Arien", "Wuk", "Misa"],
        &["Brogan", "Garrus", "Rowenna"],
        GameType::Long,
        1,
    )
    .expect("game")
}

/// The tiles of the red beach in the bands 1 and 2 (the first of each), for the spread scenes.
fn beach_tiles(game: &Game) -> (TileId, TileId) {
    let flanks = Flanks::new(game);
    let beach = game.board.zone_index("RedBeach").expect("the red beach");
    let in_band = |b| {
        *game.board.zones[beach as usize]
            .tiles
            .iter()
            .find(|&&t| flanks.band(t) == Some(b))
            .expect("a tile in the band")
    };
    (in_band(1), in_band(2))
}

#[test]
fn a_band_no_ally_has_set_out_to_is_worth_the_spread() {
    let (game, mut st) = trio();
    let (mid, low) = beach_tiles(&game);
    let hex = |t: TileId| game.board.tile(t).hex;
    let req = Request::new(
        ReqKind::SelectHex,
        Player::Hero(0),
        Prompt::new("Select tile"),
        vec![Sel::Hex(hex(low)), Sel::Hex(hex(mid))],
    );
    let spread = Style {
        spread: 2.0,
        ..Style::legacy()
    };
    let scores = |st: &State, style| tile_scores_as(&game, st, 0, &req, style);

    // Nobody has left the base: no band is taken, no tile is worth more.
    assert_close(&scores(&st, spread), &scores(&st, Style::legacy()));

    // Wuk stands on the beach in the band of `low`: the other band is worth the spread.
    let wuk = st.hero_entity(1);
    st.place(wuk, low);
    let old = scores(&st, Style::legacy());
    assert_close(&scores(&st, spread), &[old[0], old[1] + 2.0]);

    // Misa on the other band: both options' bands are taken, neither is worth more.
    let misa = st.hero_entity(2);
    st.place(misa, mid);
    assert_close(&scores(&st, spread), &scores(&st, Style::legacy()));

    // Back to Wuk alone, in the second round: the opening is over.
    st.remove(misa);
    st.round = 2;
    assert_close(&scores(&st, spread), &scores(&st, Style::legacy()));
}

/// The engine asking for the target of an attack of `damage`: the damage is in the context and the
/// reaction window is the next step (`AttackSequence`).
fn aim_an_attack(t: &mut Table, damage: i64) {
    t.st.ctx.set(Key::AttackDamage, Val::Int(damage));
    t.st.stack.push(Frame {
        base: Base::default(),
        step: Step::ReactionWindow {
            target_key: Key::VictimId,
        },
    });
    t.st.stack.push(Frame {
        base: Base::default(),
        step: Step::Select(Box::new(SelectStep::unit(
            "Select Attack Target",
            Key::VictimId,
            Vec::new(),
        ))),
    });
}

/// The chance that Brogan, next to Arien with the hand the game dealt, blocks an attack of `damage`.
fn brogan_blocks(t: &Table, damage: i32) -> f64 {
    goa2_bot::block::attack_reach(&t.game, &t.st, ARIEN, damage, 1)
        .chance
        .expect("a hero in reach with a deck")
}

/// A hero that probably blocks the attack is worth less as its target by the chance times the knob;
/// the minion next to it, which never blocks, is worth what it was, and a hero with no card in hand
/// is too.
#[test]
fn a_hero_that_holds_a_block_is_worth_less_as_an_attack_target() {
    let (mut t, minion) = target_scene(1);
    aim_an_attack(&mut t, 1);
    let req = t.unit_request(&[t.brogan, minion]);
    let chance = brogan_blocks(&t, 1);
    assert!(
        chance > 0.9,
        "any defense card blocks an attack of 1: {chance}"
    );

    let old = t.option_scores(&req, Style::legacy());
    assert_eq!(old[0], old[1], "a hero and a minion are worth the same");
    let nudged = t.option_scores(
        &req,
        Style {
            block_target: 3.0,
            ..Style::legacy()
        },
    );
    assert_close(&nudged, &[old[0] - 3.0 * chance, old[1]]);
    assert!(nudged[1] > nudged[0], "the minion wins");

    // The other knobs say nothing about the target.
    let others = t.option_scores(
        &req,
        Style {
            block_plan: 6.0,
            block_menu: 6.0,
            ..Style::legacy()
        },
    );
    assert_close(&others, &old);

    // A defense of 99 is out of reach of every card of the deck: nothing to fear.
    let mut strong = t;
    strong.st.ctx.set(Key::AttackDamage, Val::Int(99));
    let strong_req = strong.unit_request(&[strong.brogan, minion]);
    let scores = strong.option_scores(
        &strong_req,
        Style {
            block_target: 3.0,
            ..Style::legacy()
        },
    );
    assert_close(&scores, &old);

    // A hero with no card in hand blocks nothing, whatever the deck.
    let (mut t, minion) = target_scene(1);
    aim_an_attack(&mut t, 1);
    t.st.heroes[BROGAN as usize].hand.clear();
    let req = t.unit_request(&[t.brogan, minion]);
    let scores = t.option_scores(
        &req,
        Style {
            block_target: 3.0,
            ..Style::legacy()
        },
    );
    assert_close(&scores, &old);
}

/// Only the request that picks an attack's target is read: the same two options with no attack on the
/// stack, or with the reaction window not next (a text's own selection), score as they did.
#[test]
fn the_target_of_anything_but_an_attack_is_not_asked_about_blocks() {
    let nudged = Style {
        block_target: 3.0,
        ..Style::legacy()
    };
    let (t, minion) = target_scene(1);
    let req = t.unit_request(&[t.brogan, minion]);
    let before = t.option_scores(&req, Style::legacy());
    assert_close(&t.option_scores(&req, nudged), &before);

    let (mut t, minion) = target_scene(1);
    t.st.ctx.set(Key::AttackDamage, Val::Int(1));
    for step in [
        Step::ResolveDefenseText,
        Step::Select(Box::new(SelectStep::unit(
            "Select Attack Target",
            Key::VictimId,
            Vec::new(),
        ))),
    ] {
        t.st.stack.push(Frame {
            base: Base::default(),
            step,
        });
    }
    let req = t.unit_request(&[t.brogan, minion]);
    assert_close(&t.option_scores(&req, nudged), &before);
}

/// Arien next to Brogan: the planning score of an attack card and the menu's score of its Attack.
fn duel() -> Table {
    let mut t = Table::new();
    let tile = t.game.board.zones[t.zone as usize].tiles[0];
    let me = t.arien;
    t.put(me, tile);
    let brogan = t.brogan;
    t.put_near(brogan, tile, 1);
    t
}

/// The menu of the card Arien has committed, Dangerous Current (an attack 6): Attack, then Hold.
fn attack_menu(t: &mut Table) -> Request {
    let card = t.card("dangerous_current");
    t.st.heroes[ARIEN as usize].current = Some(card);
    t.st.current_actor = Some(t.arien);
    let mut req = Request::new(
        ReqKind::ChooseAction,
        Player::Hero(ARIEN),
        Prompt::new("Choose action"),
        vec![Sel::Action(Action::Attack), Sel::Action(Action::Hold)],
    );
    let mut attack = OptionInfo::new("Attack");
    attack.metadata[0] = Some(("value", V::Int(6)));
    req.option_info = vec![attack, OptionInfo::new("Hold")];
    req
}

/// An attack card whose only target probably blocks it scores less in planning, by the chance times the
/// knob; with a minion to hit instead, or nobody to block, it scores what it did.
#[test]
fn a_card_that_attacks_a_hero_that_blocks_scores_less_in_planning() {
    let hand = ["dangerous_current", "liquid_leap"];
    let mut t = duel();
    let chance = goa2_bot::block::attack_reach(&t.game, &t.st, ARIEN, 6, 1)
        .chance
        .expect("a hero in reach with a deck");
    assert!(chance > 0.5, "Brogan's hand of five: {chance}");
    let old = t.card_scores(&hand, Style::legacy());
    let nudged = t.card_scores(
        &hand,
        Style {
            block_plan: 3.0,
            ..Style::legacy()
        },
    );
    assert_close(&nudged, &[old[0] - 3.0 * chance, old[1]]);
    // The other two knobs say nothing about the card.
    let others = t.card_scores(
        &hand,
        Style {
            block_menu: 6.0,
            block_target: 6.0,
            ..Style::legacy()
        },
    );
    assert_close(&others, &old);

    // Nobody can block with no card in hand.
    t.st.heroes[BROGAN as usize].hand.clear();
    let empty = t.card_scores(
        &hand,
        Style {
            block_plan: 3.0,
            ..Style::legacy()
        },
    );
    assert_close(&empty, &old);

    // A minion in reach is a target that cannot block: the attack is worth what it was.
    let mut t = duel();
    let tile = t.pos(t.arien);
    let minion = t.blue[0];
    t.put_near(minion, tile, 1);
    let old = t.card_scores(&hand, Style::legacy());
    let nudged = t.card_scores(
        &hand,
        Style {
            block_plan: 3.0,
            ..Style::legacy()
        },
    );
    assert_close(&nudged, &old);
}

/// The same in the menu: the Attack of a card whose best target probably blocks it loses the chance times
/// the knob, a Hold does not, and a minion next to the hero (an attack that lands) keeps the Attack's score.
#[test]
fn the_attack_of_the_menu_loses_the_chance_of_a_block() {
    let mut t = duel();
    let req = attack_menu(&mut t);
    let chance = goa2_bot::block::attack_reach(&t.game, &t.st, ARIEN, 6, 1)
        .chance
        .expect("a hero in reach with a deck");
    let old = t.option_scores(&req, Style::legacy());
    assert_eq!(old[0], 5.0, "the flat priority of an attack with text");
    let nudged = t.option_scores(
        &req,
        Style {
            block_menu: 3.0,
            ..Style::legacy()
        },
    );
    assert_close(&nudged, &[old[0] - 3.0 * chance, old[1]]);
    let others = t.option_scores(
        &req,
        Style {
            block_plan: 6.0,
            block_target: 6.0,
            ..Style::legacy()
        },
    );
    assert_close(&others, &old);

    let mut t = duel();
    let tile = t.pos(t.arien);
    let minion = t.blue[0];
    t.put_near(minion, tile, 1);
    let req = attack_menu(&mut t);
    let nudged = t.option_scores(
        &req,
        Style {
            block_menu: 3.0,
            ..Style::legacy()
        },
    );
    assert_close(&nudged, &t.option_scores(&req, Style::legacy()));
}
