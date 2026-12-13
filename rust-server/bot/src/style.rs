//! The rule of thumb's style as data: every number that shapes *how* it plays.
//!
//! The rule of thumb is a set of fixed scores (which card, which target, which tile). Those scores
//! used to be constants spread over `thumb.rs`, `answer.rs` and `rehearse.rs`; they are weights of
//! one `Style` now, passed to `Thumb` (one per hero). `Style::legacy()` is the original rule of
//! thumb to the bit (every recorded-game test runs on it); `Style::default()` is the `brawler`
//! preset: the same, plus the card economy knobs at the values that fix the blunders the live
//! games showed (a gold card spent on a one-hex move; the whole team on one side of the map in round
//! 1; a stop in the jungle's far corner). A knob the rule of thumb lacked has weight 0 in `legacy` and
//! adds nothing then.
//!
//! The point: a bot that only ever plays one style trains against, and is measured against, a
//! mirror. With styles as data the league (`league`) can play different ways of playing against each
//! other, and the generator can give every hero of a game its own sampled style.
//!
//! One table (`knobs!`) holds each knob's name, default and sampling range; the struct, the default,
//! `Style::KNOBS` (what the league prints and the docs list) and `Style::sampled` all come from it.

use goa2::data::Action;
use goa2::py::PyRandom;

macro_rules! knobs {
    ($($(#[$doc:meta])* $name:ident: $default:expr, $lo:expr, $hi:expr;)*) => {
        /// The weights of the rule of thumb. See the module documentation.
        #[derive(Copy, Clone, Debug, PartialEq)]
        pub struct Style {
            $($(#[$doc])* pub $name: f64,)*
        }

        impl Default for Style {
            /// Today's rule of thumb (the `brawler` preset).
            fn default() -> Style {
                Style { $($name: $default,)* }
            }
        }

        impl Style {
            /// Every knob: name, default, lowest and highest value `Style::sampled` draws.
            pub const KNOBS: &'static [(&'static str, f64, f64, f64)] =
                &[$((stringify!($name), $default, $lo, $hi),)*];

            /// Every weight drawn uniformly from its range, in the order of `KNOBS`, one draw each.
            pub fn sampled(rng: &mut PyRandom) -> Style {
                Style { $($name: $lo + ($hi - $lo) * rng.random(),)* }
            }

            /// The weights in the order of `KNOBS`.
            pub fn values(&self) -> Vec<f64> {
                vec![$(self.$name,)*]
            }

            /// The opposite of `values`; `None` if `values` is not one weight per knob.
            pub fn from_values(values: &[f64]) -> Option<Style> {
                if values.len() != Self::KNOBS.len() {
                    return None;
                }
                let mut next = values.iter().copied();
                Some(Style { $($name: next.next()?,)* })
            }
        }
    };
}

knobs! {
    // --- The card committed in planning (`card_action_score`) ---
    /// An attack with a target in range scores this plus its value. Against 6 for a skill or a
    /// move, so a high premium means "whenever anything is in range, attack it".
    attack_premium: 15.0, 0.0, 20.0;
    /// Added to the attack's score when it can hit an enemy hero (new knob).
    attack_hero_bonus: 0.0, -6.0, 6.0;
    /// Added to the attack's score when it can hit an enemy minion (new knob).
    attack_minion_bonus: 0.0, -6.0, 6.0;
    /// A skill's score.
    skill_score: 6.0, 3.0, 9.0;
    /// A move's score when no enemy is within 2 tiles.
    move_far: 6.0, 3.0, 9.0;
    /// A move's score with an enemy within 2 tiles.
    move_near: 5.0, 3.0, 9.0;
    /// Added to a move's score when an enemy minion that is not next to an enemy hero is out of
    /// reach of a plain step, so a style can prefer walking to a minion over hitting the hero in
    /// front of it (new knob).
    minion_walk: 0.0, 0.0, 6.0;
    /// Subtracted from a card's score per point of its defense value, so the best defenders stay in
    /// hand for when the hero is attacked (new knob).
    keep_defense: 0.0, 0.0, 1.0;

    // --- The action menu (`CHOOSE_ACTION` priority) ---
    /// Priority of an attack in the action menu.
    prio_attack: 5.0, 4.0, 6.0;
    /// Priority of a skill.
    prio_skill: 4.0, 3.0, 5.0;
    /// Priority of a fast travel.
    prio_fast_travel: 3.5, 2.5, 4.5;
    /// Priority of a plain movement.
    prio_movement: 3.0, 2.0, 4.0;

    // --- The hints of the bot humans face (`live_hints`) ---
    /// Added to a movement card when the hero is far from the fight.
    live_advance: 0.5, 0.0, 1.5;
    /// Subtracted from an attack card that has nothing to hit while the hero is far from the fight.
    live_keep_attack: 0.5, 0.0, 1.5;
    /// Added to the round-1 opening cards and to a piece card whose pieces are wanted in the fight.
    live_opening: 1.5, 0.0, 3.0;
    /// Subtracted from a walk when the fast travel is better.
    live_fast_travel: 0.5, 0.0, 1.5;

    // --- Targets (`unit_id_score`) ---
    /// An enemy hero as a target.
    hero_target: 10.0, 6.0, 14.0;
    /// An enemy minion as a target.
    minion_target: 10.0, 6.0, 14.0;
    /// Added to an enemy unit standing in a battle zone.
    battle_bonus: 2.0, 0.0, 6.0;
    /// An enemy minion in a battle zone is worth this divided by the enemy minions left there, when
    /// the team has a minion there too: the last one is the push (new knob).
    wave_target: 0.0, 0.0, 12.0;

    // --- Tiles (`position_score`) ---
    /// Points per zone closer to the fight.
    zone_step: 10.0, 7.0, 13.0;
    /// The pull of approaching the nearest enemy hero (up to 1 point inside a zone, times this).
    approach_hero: 1.0, 0.0, 6.0;
    /// The same for the nearest enemy minion.
    approach_minion: 1.0, 0.0, 6.0;
    /// Cost, per enemy hero that still acts this turn and hits the tile, of ending the move there.
    exposure: 5.0, 0.0, 12.0;
    /// The pull of the enemy minions in a battle zone, each worth 1 over the enemy minions left
    /// there (new knob).
    wave_position: 0.0, 0.0, 8.0;

    // --- The trial of an option (`play_out`, in units of a life) ---
    /// A life counter taken from the enemy (or lost).
    trial_life: 1.0, 0.5, 1.5;
    /// A coin won.
    trial_gold: 0.1, 0.0, 0.4;
    /// A minion defeated, times its value (2, a heavy one 4).
    trial_minion: 0.25, 0.0, 0.6;
    /// Points of position (10 per zone) that make one life: a zone closer to the fight is worth
    /// 10 over this.
    trial_zone_scale: 20.0, 10.0, 40.0;
    /// Added per minion of advantage in the battle zones the option leaves behind (new knob).
    trial_wave: 0.0, 0.0, 0.6;

    // --- What a card is worth later in the round (`card_actions`, `score_card`; the blunder
    // notebook's type P). The four turns of a round play four of the hand's five cards, so a card
    // spent now is a card missing from the turns that follow. All of these are 0 in `Style::legacy`. ---
    /// Subtracted from a move's score per hex it falls short of the way worth walking (to the
    /// hex next to the nearest enemy, at most 4 hexes): a move is not worth the same whatever its
    /// distance. A move that goes all the way keeps its flat score.
    move_gain: 0.25, 0.0, 1.5;
    /// Subtracted from the score of an attack card that has no target now, spent on something
    /// else: it would be worth an attack in a later turn. Full on the round's first turn, 2/3 on
    /// the second, 1/3 on the third, and 0 on the last (no later turn to keep it for).
    keep_attack: 1.5, 0.0, 3.0;
    /// The same, on top of `keep_attack`, for the gold card: the best attack of the hand, and the
    /// one that moves the least.
    keep_gold: 1.0, 0.0, 3.0;
    /// Subtracted, per point of defense that spending the card takes from the hand's best
    /// defender, when an enemy hero is close enough to attack this round; scaled by the later
    /// turns like `keep_attack`.
    keep_guard: 0.25, 0.0, 1.0;
    /// Added to a move's score per hex it gains away from an enemy hero that is close, when the
    /// rest of the hand does not defend as much as `flee_threat`: the way out of a fight the hero
    /// cannot take. Off by default: at 0.5 it lost to the same style without it in the league
    /// (docs/pesquisa/blunder-notebook.md); it is here for the styles the evolution samples.
    flee: 0.0, 0.0, 1.5;
    /// The attack the rule of thumb expects from an enemy hero that is close (their cards are
    /// hidden): fleeing pays when the best defense left in the hand is below it.
    flee_threat: 5.0, 2.0, 9.0;

    // --- Where in the fight a hero goes (`position_score`; the blunder notebook's types R1 and J).
    // Both are 0 in `Style::legacy`. ---
    /// Added to a tile in round 1 when no ally has set out to its band: the battle zone is cut in
    /// three bands across the lane (`flanks.rs`), and a team of three that piles up on one side
    /// leaves the other two open. Every hero that already stands outside the base holds its band, so
    /// the team spreads without talking. Small against a zone (10) and a threat (`exposure`), larger
    /// than the pull of approaching an enemy (1). **Off by default (12/12/2026):** on the live
    /// server's search (`SearchConfig::classic`, the lock, 800 simulations) it made three of five
    /// bots hold in base on round 1, turn 1 instead of fast travelling (game 44c0f0bad03c), with
    /// either network; at 0 the same search fast travels. The leagues that measured it (the plain
    /// rule of thumb, and the hybrid search at 32 simulations without the lock) did not show it.
    /// The cause is two things together: with the band term the rule of thumb's own continuation
    /// after a fast travel is worse (in its rollouts to the end of round 1 a hero of the team ends
    /// defeated after a fast travel or a walk, and none after a Hold), and the search
    /// valued a fast travel by its mean over about fifty destinations, which a Hold never pays
    /// (`lock::line`). The second is fixed (the lock reads the best line); the first is why this
    /// stays off until the knob is measured again on the live config.
    spread: 0.0, 0.0, 6.0;
    /// Subtracted from a jungle tile that no tile outside the jungle touches (`Flanks::is_pocket`):
    /// a hero stopped there is out of the fight and out of the way of everything. More than the
    /// pull of the enemy (1) and the band (`spread`) together, less than a zone (10): it picks
    /// another tile of the same zone, and still prefers the pocket to staying home.
    pocket: 4.0, 0.0, 10.0;

    // --- The card spent on a fast travel (the blunder notebook's round 1 cards). 0 in `Style::legacy`. ---
    /// Subtracted from a card's move, per hex, when the hero will fast travel with it (far from
    /// the fight, the card offers the fast travel, and its own move has no text): the fast travel
    /// does not use the move, so the card spent on it should be the one whose move is worth least
    /// later (the green card, not the blue one). While it holds, the move's length no longer earns
    /// `move_gain`. Scaled by the later turns like `keep_attack`. (Blunder notebook, 12/12: all
    /// five bots opened with the blue card.)
    keep_move: 0.3, 0.0, 1.0;

    // --- The attack that the defender is likely to block (the blunder notebook's "attacks into a
    // block"). Each is a number of points taken off, times the chance that the defender holds a card
    // that blocks (`block::block_chance`: the hand's size and the decks the public supports; a minion
    // never blocks, and neither does a hero with no card in hand). All 0 in `Style::legacy`. ---
    /// Subtracted from the planning score of an attack card whose best target blocks with this
    /// chance (against `attack_premium` + value, about 19): between two attack cards, the one that hits
    /// a minion, or a hero who cannot block, wins. It cannot move a card past a move or a skill (6).
    block_plan: 1.5, 0.0, 6.0;
    /// Subtracted from the menu's score of the Attack action by the chance that its best target
    /// blocks (against 5 for an attack and 4 at most for a move). **Off by default (13/12/2026):** it
    /// is what turns the Attack into a move or a Hold, and in the league that lost by 7 to 12 points
    /// at 3 (the rule of thumb's attacks are worth more than their block says: the defender spends
    /// the card, and the text still runs), by about 2 at 1.5. The range stops at 3 for the styles the
    /// evolution samples.
    block_menu: 0.0, 0.0, 3.0;
    /// Subtracted from a hero's target score (10) by the chance that the hero blocks the attack being
    /// aimed: a minion, or a hero who cannot block, is aimed at before one who probably does.
    block_target: 1.5, 0.0, 6.0;
}

impl Style {
    /// `_ACTION_PRIORITY`: what an action is worth in the menu when no rule of its own scores it.
    pub(crate) fn action_priority(&self, action: Action) -> f64 {
        match action {
            Action::Attack => self.prio_attack,
            Action::Skill => self.prio_skill,
            Action::Movement => self.prio_movement,
            // The engine already proved there is a safe zone when it offers the fast travel.
            Action::FastTravel => self.prio_fast_travel,
            Action::Defense => 2.0,
            Action::Clear => 1.0,
            Action::Hold | Action::DefenseSkill => 0.0,
        }
    }

    /// The default: fights whenever anything is in range, keeps the cards that are worth more
    /// later in the round (the card economy knobs at their defaults) and keeps out of the jungle's
    /// pockets. The round 1 spread is off (see `spread`).
    pub fn brawler() -> Style {
        Style::default()
    }

    /// The rule of thumb as it was before the card economy and the places: every knob of "what a card
    /// is worth later in the round" at 0, so a move scores the same whatever its distance and
    /// nothing keeps a card for a later turn, and no tile is worth more for its band or less for
    /// being a pocket. Reproduces the recorded games (`guided.rs`) bit for bit.
    pub fn legacy() -> Style {
        Style {
            move_gain: 0.0,
            keep_attack: 0.0,
            keep_gold: 0.0,
            keep_guard: 0.0,
            keep_move: 0.0,
            flee: 0.0,
            spread: 0.0,
            pocket: 0.0,
            block_plan: 0.0,
            block_menu: 0.0,
            block_target: 0.0,
            ..Style::default()
        }
    }

    /// Minions and gold worth more, the hero's life less: an attack that can only hit a hero loses
    /// to walking to a minion, the nearest minion pulls harder than the nearest hero.
    pub fn farmer() -> Style {
        Style {
            attack_premium: 4.0,
            attack_hero_bonus: -3.0,
            attack_minion_bonus: 3.0,
            minion_walk: 3.0,
            hero_target: 7.0,
            minion_target: 13.0,
            approach_hero: 0.5,
            approach_minion: 4.0,
            trial_life: 0.7,
            trial_gold: 0.3,
            trial_minion: 0.5,
            ..Style::default()
        }
    }

    /// The wave counts: minions in the battle zone matter more as fewer are left, tiles near them
    /// pull, and a trial that widens the minion advantage scores.
    pub fn pusher() -> Style {
        Style {
            attack_minion_bonus: 1.5,
            minion_walk: 1.5,
            minion_target: 11.0,
            approach_minion: 2.0,
            wave_target: 10.0,
            wave_position: 6.0,
            trial_wave: 0.5,
            ..Style::default()
        }
    }

    /// Does not like to be hit: ending a move where an enemy hits costs more than twice as much,
    /// and the cards that defend best stay in hand.
    pub fn cautious() -> Style {
        Style {
            exposure: 12.0,
            keep_defense: 0.6,
            ..Style::default()
        }
    }

    /// A preset by name.
    pub fn preset(name: &str) -> Option<Style> {
        Some(match name {
            "brawler" => Style::brawler(),
            "farmer" => Style::farmer(),
            "pusher" => Style::pusher(),
            "cautious" => Style::cautious(),
            _ => return None,
        })
    }

    /// The style a hero draws in a game: `Style::sampled` from a generator seeded by the game's
    /// seed and the hero's place at the table. The same game and hero always draw the same style,
    /// whoever asks and in whatever order.
    pub fn for_hero(world_seed: u64, hero: usize) -> Style {
        const SALT: u128 = 0x57_79_1E_5A_17;
        let seed = (u128::from(world_seed) << 8 | hero as u128 & 0xFF) ^ (SALT << 64);
        Style::sampled(&mut PyRandom::from_int(seed))
    }

    /// `{knob: weight}`, in the order of `KNOBS`: what `evolve` writes and `file:PATH` reads.
    pub fn to_json(&self) -> serde_json::Value {
        let weights = Style::KNOBS.iter().zip(self.values());
        serde_json::Value::Object(weights.map(|(k, v)| (k.0.to_string(), v.into())).collect())
    }

    /// The opposite of `to_json`. A knob left out keeps its default; an unknown name or a weight
    /// that is not a number is an error (a typo would otherwise be silently ignored).
    pub fn from_json(json: &serde_json::Value) -> Result<Style, String> {
        let map = json
            .as_object()
            .ok_or("a style is a {knob: weight} object")?;
        if let Some(unknown) = map.keys().find(|k| !Style::KNOBS.iter().any(|n| n.0 == *k)) {
            return Err(format!("{unknown:?} is not a knob"));
        }
        let values = Style::KNOBS
            .iter()
            .map(|&(name, default, ..)| match map.get(name) {
                None => Ok(default),
                Some(v) => v.as_f64().ok_or(format!("{name}: {v} is not a number")),
            })
            .collect::<Result<Vec<f64>, String>>()?;
        Style::from_values(&values).ok_or_else(|| "wrong number of knobs".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The table is consistent: the default sits inside every knob's range, the ranges are not
    /// backwards, and the three non-default presets only touch knobs of the table.
    #[test]
    fn the_table_is_consistent() {
        for &(name, default, lo, hi) in Style::KNOBS {
            assert!(
                lo <= default && default <= hi,
                "{name}: {default} not in {lo}..{hi}"
            );
        }
        assert_eq!(Style::KNOBS.len(), Style::default().values().len());
        for (name, preset) in [
            ("farmer", Style::farmer()),
            ("pusher", Style::pusher()),
            ("cautious", Style::cautious()),
        ] {
            assert_ne!(preset, Style::default(), "{name} is the default");
            for (&(knob, _, lo, hi), v) in Style::KNOBS.iter().zip(preset.values()) {
                assert!(lo <= v && v <= hi, "{name}.{knob} = {v} outside {lo}..{hi}");
            }
        }
        assert_eq!(Style::preset("brawler"), Some(Style::default()));
        assert_eq!(Style::preset("nobody"), None);
    }

    /// `legacy` is the default with the card economy and the places off, and nothing else: the knobs
    /// that price a card's worth in a later turn, the band and the pocket are 0, every other knob is
    /// the default's. (`flee` is 0 in the default too: it lost in the league; and `spread`: it held
    /// the live search in base; and `block_menu`: it lost in the league. The other two block knobs
    /// are on in the default and 0 in `legacy`.)
    #[test]
    fn legacy_is_the_default_without_the_card_economy() {
        let economy = [
            "move_gain",
            "keep_attack",
            "keep_gold",
            "keep_guard",
            "keep_move",
            "flee",
            "spread",
            "pocket",
            "block_plan",
            "block_menu",
            "block_target",
        ];
        let (old, new) = (Style::legacy().values(), Style::default().values());
        for ((&(name, ..), old), new) in Style::KNOBS.iter().zip(old).zip(new) {
            if economy.contains(&name) {
                assert_eq!(old, 0.0, "{name}");
                assert_eq!(
                    new == 0.0,
                    matches!(name, "flee" | "spread" | "block_menu"),
                    "{name}"
                );
            } else {
                assert_eq!(old, new, "{name}");
            }
        }
    }

    /// A sampled style is reproducible from the game seed and the hero, differs between heroes and
    /// games, and stays inside the ranges.
    #[test]
    fn a_sampled_style_is_reproducible_and_inside_the_ranges() {
        let a = Style::for_hero(1234, 2);
        assert_eq!(a, Style::for_hero(1234, 2));
        assert_ne!(a, Style::for_hero(1234, 3));
        assert_ne!(a, Style::for_hero(1235, 2));
        for hero in 0..10 {
            let s = Style::for_hero(77, hero);
            for (&(knob, _, lo, hi), v) in Style::KNOBS.iter().zip(s.values()) {
                assert!(lo <= v && v <= hi, "{knob} = {v} outside {lo}..{hi}");
            }
        }
    }

    /// A style survives the trip through JSON; a missing knob is its default, a typo is an error.
    #[test]
    fn a_style_goes_to_json_and_back() {
        let farmer = Style::farmer();
        assert_eq!(Style::from_json(&farmer.to_json()), Ok(farmer));
        let partial = serde_json::json!({"exposure": 12.0, "keep_defense": 0.6});
        assert_eq!(Style::from_json(&partial), Ok(Style::cautious()));
        assert!(Style::from_json(&serde_json::json!({"exposur": 12.0})).is_err());
        assert!(Style::from_json(&serde_json::json!({"exposure": "12"})).is_err());
    }
}
