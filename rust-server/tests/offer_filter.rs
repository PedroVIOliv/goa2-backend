//! The bot-only offer filter (`Game::offer_filter`): per seat, off by default, and what the engine
//! offers with it on and off. Production's questions are the default; the filter only narrows what a
//! seat with it on is offered.

use goa2::data::heroes;
use goa2::domain::board::Board;
use goa2::domain::state::{Game, GameType, State, create_game};
use goa2::engine::probe::narrows;

fn table() -> (Game, State) {
    let all = heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    create_game(
        board,
        &all,
        &["Arien", "Wasp"],
        &["Brogan", "Garrus"],
        GameType::Quick,
        1,
    )
    .unwrap()
}

#[test]
fn the_filter_is_off_for_every_seat_by_default() {
    let (game, st) = table();
    assert_eq!(game.offer_filter, 0);
    for h in 0..4 {
        assert!(!game.offer_filtered(h));
        assert!(!narrows(&game, &st, h));
    }
}

#[test]
fn the_filter_is_set_and_read_per_seat() {
    let (mut game, mut st) = table();
    game.set_offer_filter([1, 3]);
    assert_eq!(game.offer_filter, 0b1010);
    assert_eq!(
        (0..4).map(|h| game.offer_filtered(h)).collect::<Vec<_>>(),
        [false, true, false, true]
    );
    // A later call replaces the set, it does not add to it.
    game.set_offer_filter([0]);
    assert_eq!(game.offer_filter, 0b0001);
    game.filter_offers_of_all();
    assert_eq!(game.offer_filter, 0b1111);
    // Seats that do not fit the mask are ignored, and reading them gives no.
    game.set_offer_filter([2, 16, 200]);
    assert_eq!(game.offer_filter, 0b0100);
    assert!(!game.offer_filtered(16) && !game.offer_filtered(255));
    // Inside a rehearsal the filter always applies (the rehearsal only started for a seat that has it).
    game.set_offer_filter([]);
    assert!(!narrows(&game, &st, 0));
    st.probe_depth = 1;
    assert!(narrows(&game, &st, 0));
}

// ---- What each rule offers with the filter off (production) and on (the bot) ----------------------------

use goa2::data::Action;
use goa2::domain::state::{EntityId, Phase};
use goa2::engine::context::{Key, Val};
use goa2::engine::filters::Filter;
use goa2::engine::steps::utility::MayRepeat;
use goa2::engine::steps::{SelectStep, Step};
use goa2::engine::{Choice, ReqKind, Sel, process_stack, submit_input};

/// A game of `red` against `blue` with the first red hero acting.
fn game(red: &[&str], blue: &[&str]) -> (Game, State) {
    let all = heroes().unwrap();
    let board = Board::builtin("forgotten_island").unwrap();
    let (game, mut st) = create_game(board, &all, red, blue, GameType::Long, 1).unwrap();
    st.current_actor = Some(st.hero_entity(0));
    st.phase = Phase::Resolution;
    (game, st)
}

/// `n` free tiles in a straight line with no terrain, the first to the last.
fn free_line(g: &Game, st: &State, n: usize) -> Vec<u16> {
    let free = |t: u16| st.occupant[t as usize].is_none() && !g.board.tile(t).terrain;
    (0..g.board.tiles.len() as u16)
        .flat_map(|t0| (0..6).map(move |dir| (t0, dir)))
        .find_map(|(t0, dir)| {
            let mut line = vec![t0];
            while line.len() < n {
                let next = g
                    .board
                    .tile_at(g.board.tile(*line.last()?).hex.neighbor(dir))?;
                line.push(next);
            }
            line.iter().all(|t| free(*t)).then_some(line)
        })
        .unwrap()
}

fn card_by_effect(g: &Game, hero: usize, id: &str) -> u16 {
    g.heroes[hero]
        .deck
        .clone()
        .find(|c| g.cards[*c as usize].effect_id == id)
        .unwrap()
}

/// Brogan (red) holds `effect` as the card of the turn; Arien (blue) stands `enemy_at` tiles away, in a
/// straight line (`None`: far away), and nobody else is on the board. `filter`: the offer filter on for Brogan.
fn brogan_with(effect: &str, enemy_at: Option<usize>, filter: bool) -> (Game, State) {
    let (mut g, mut st) = game(&["Brogan"], &["Arien"]);
    for team in 0..2 {
        for m in st.minions[team].clone() {
            if st.pos[m as usize].is_some() {
                st.remove(m);
            }
        }
    }
    let line = free_line(&g, &st, 6);
    let (me, arien): (EntityId, EntityId) = (st.hero_entity(0), st.hero_entity(1));
    st.place(me, line[0]);
    st.place(arien, line[enemy_at.unwrap_or(5)]);
    let card = card_by_effect(&g, 0, effect);
    st.heroes[0].hand.retain(|c| *c != card);
    st.heroes[0].current = Some(card);
    st.cards[card as usize].facedown = false;
    if filter {
        g.set_offer_filter([0]);
    }
    (g, st)
}

/// What the turn's action menu offers for the card of the turn.
fn menu(g: &Game, st: &mut State) -> Vec<Sel> {
    st.stack.push(Step::ResolveCard { hero: 0 }.into());
    process_stack(g, st);
    let request = st.request.clone().expect("the menu is asked");
    assert_eq!(request.kind, ReqKind::ChooseAction);
    request.options
}

/// The modes of "Choose one" once the attack is chosen: the open request after answering the menu.
fn modes(g: &Game, st: &mut State) -> Vec<Sel> {
    submit_input(st, Sel::Action(Action::Attack)).unwrap();
    process_stack(g, st);
    let request = st.request.clone().expect("the mode is asked");
    assert_eq!(request.kind, ReqKind::SelectNumber);
    request.options
}

fn mode(n: i64) -> Sel {
    Sel::Int(n)
}

/// Throwing Axe and Throwing Spear: "choose one: target an adjacent unit; or you may discard a card (and,
/// for the spear, have a card in the discard), then target a unit in range 2". The dry run does not count
/// the optional discard as "does something" when what follows it has nothing to target.
#[test]
fn the_throwing_cards_are_not_offered_when_nobody_is_in_range() {
    for effect in ["throwing_axe", "throwing_spear"] {
        // Filter off: production's menu, attack included, with both modes.
        let (g, mut st) = brogan_with(effect, None, false);
        assert!(
            menu(&g, &mut st).contains(&Sel::Action(Action::Attack)),
            "{effect}: production offers the attack"
        );
        assert_eq!(modes(&g, &mut st), [mode(1), mode(2)], "{effect}");

        // Filter on, nobody within 2: no attack in the menu.
        let (g, mut st) = brogan_with(effect, None, true);
        assert!(
            !menu(&g, &mut st).contains(&Sel::Action(Action::Attack)),
            "{effect}: nobody is in range"
        );
    }
}

#[test]
fn the_throwing_cards_offer_the_mode_that_has_a_target() {
    for effect in ["throwing_axe", "throwing_spear"] {
        // An enemy at distance 2 only: the attack is offered, and only the ranged mode.
        let (g, mut st) = brogan_with(effect, Some(2), true);
        assert!(menu(&g, &mut st).contains(&Sel::Action(Action::Attack)));
        assert_eq!(modes(&g, &mut st), [mode(2)], "{effect}: distance 2");

        // An enemy next to Brogan: the attack is offered, and the adjacent mode with it (the ranged
        // one is legal too, since adjacent is within range 2, and costs a card: it stays on offer).
        let (g, mut st) = brogan_with(effect, Some(1), true);
        assert!(menu(&g, &mut st).contains(&Sel::Action(Action::Attack)));
        let offered = modes(&g, &mut st);
        assert!(offered.contains(&mode(1)), "{effect}: adjacent");

        // The same enemy at distance 2 with the filter off: production offers both modes.
        let (g, mut st) = brogan_with(effect, Some(2), false);
        assert!(menu(&g, &mut st).contains(&Sel::Action(Action::Attack)));
        assert_eq!(
            modes(&g, &mut st),
            [mode(1), mode(2)],
            "{effect}: filter off"
        );
    }
}

/// NebKher's laugh: production asks YES/NO. A seat with the filter on is asked YES only, and the question is
/// forced; where the engine answers forced questions by itself, nothing is asked and the laugh happens.
#[test]
fn the_laugh_is_a_question_with_the_filter_off_and_a_forced_yes_with_it_on() {
    let laugh = || Step::Laugh {
        output_key: Key::DlLaughed,
    };
    // Production: a confirm with both answers, not forced.
    let (g, mut st) = game(&["NebKher"], &["Brogan"]);
    st.stack.push(laugh().into());
    process_stack(&g, &mut st);
    let q = st.request.clone().expect("asks");
    assert_eq!(q.kind, ReqKind::ConfirmPassive);
    assert_eq!(q.prompt.render(&g, &st, &q.options), "Laugh diabolically?");
    assert_eq!(
        q.options,
        [Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)]
    );
    assert!(!q.forced);
    // NO: nothing laughs.
    submit_input(&mut st, Sel::Choice(Choice::No)).unwrap();
    process_stack(&g, &mut st);
    assert!(st.request.is_none() && st.ctx.get(Key::DlLaughed).is_none());

    // Filter on: YES only, forced, and left open (the live server answers it as an `automatic` input).
    let (mut g, mut st) = game(&["NebKher"], &["Brogan"]);
    g.set_offer_filter([0]);
    st.stack.push(laugh().into());
    process_stack(&g, &mut st);
    let q = st.request.clone().expect("asks");
    assert_eq!(q.options, [Sel::Choice(Choice::Yes)]);
    assert!(q.forced);
    submit_input(&mut st, Sel::Choice(Choice::Yes)).unwrap();
    process_stack(&g, &mut st);
    assert_eq!(st.ctx.get(Key::DlLaughed), Some(&Val::Bool(true)));

    // Filter on and the engine answering forced questions (bots, self-play): nothing is asked.
    let (mut g, mut st) = game(&["NebKher"], &["Brogan"]);
    g.set_offer_filter([0]);
    st.answer_forced = true;
    st.stack.push(laugh().into());
    process_stack(&g, &mut st);
    assert!(st.request.is_none());
    assert_eq!(st.ctx.get(Key::DlLaughed), Some(&Val::Bool(true)));
}

/// A repeat whose first choice has nothing to choose: production still asks YES/NO; with the filter on only NO
/// is offered, forced.
#[test]
fn an_idle_repeat_is_asked_with_the_filter_off_and_a_forced_no_with_it_on() {
    // The repeat targets an adjacent enemy; nobody is near.
    let repeat = || {
        Step::MayRepeatOnce(Box::new(MayRepeat::once(vec![
            SelectStep::unit(
                "Select a target",
                Key::VictimId,
                vec![Filter::within(1), Filter::enemy()],
            )
            .into(),
        ])))
    };
    let (g, mut st) = game(&["Arien"], &["Brogan"]);
    st.stack.push(repeat().into());
    process_stack(&g, &mut st);
    let q = st.request.clone().expect("production asks");
    assert_eq!(
        q.options,
        [Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)]
    );
    assert!(!q.forced);

    let (mut g, mut st) = game(&["Arien"], &["Brogan"]);
    g.set_offer_filter([0]);
    st.stack.push(repeat().into());
    process_stack(&g, &mut st);
    let q = st.request.clone().expect("asked, narrowed");
    assert_eq!(q.options, [Sel::Choice(Choice::No)]);
    assert!(q.forced);

    // The engine answers it for a bot: the repeat ends with no question.
    let (mut g, mut st) = game(&["Arien"], &["Brogan"]);
    g.set_offer_filter([0]);
    st.answer_forced = true;
    st.stack.push(repeat().into());
    process_stack(&g, &mut st);
    assert!(st.request.is_none() && st.stack.is_empty());
}

/// The narrowing only (`Game::human_offer_filter`, the live server's `GOA2_HUMAN_OFFER_FILTER` for human
/// seats): the attack with nobody in range is not offered, as for a bot, but NebKher's laugh keeps its NO and
/// an idle repeat offers its lone NO without forcing it.
#[test]
fn a_seat_with_only_the_narrowing_is_not_offered_dead_options_but_keeps_its_answers() {
    let (mut g, mut st) = brogan_with("throwing_axe", None, false);
    g.set_human_offer_filter([0]);
    assert!(narrows(&g, &st, 0) && !narrows(&g, &st, 1));
    assert!(!menu(&g, &mut st).contains(&Sel::Action(Action::Attack)));

    let (mut g, mut st) = game(&["NebKher"], &["Brogan"]);
    g.set_human_offer_filter([0]);
    st.stack.push(
        Step::Laugh {
            output_key: Key::DlLaughed,
        }
        .into(),
    );
    process_stack(&g, &mut st);
    let q = st.request.clone().expect("asks");
    assert_eq!(
        q.options,
        [Sel::Choice(Choice::Yes), Sel::Choice(Choice::No)]
    );
    assert!(!q.forced);

    let (mut g, mut st) = game(&["Arien"], &["Brogan"]);
    g.set_human_offer_filter([0]);
    st.answer_forced = true;
    st.stack.push(
        Step::MayRepeatOnce(Box::new(MayRepeat::once(vec![
            SelectStep::unit(
                "Select a target",
                Key::VictimId,
                vec![Filter::within(1), Filter::enemy()],
            )
            .into(),
        ])))
        .into(),
    );
    process_stack(&g, &mut st);
    let q = st
        .request
        .clone()
        .expect("asked even where forced questions are answered");
    assert_eq!(q.options, [Sel::Choice(Choice::No)]);
    assert!(!q.forced);
}

/// Brogan's charges anchor on any adjacent enemy, as in production: an enemy hero that is immune to Brogan's
/// actions still anchors the charge. Mad Dash moves 2 in a straight line to a tile next to an enemy; Arien, immune,
/// stands 3 tiles away in the line. The tile two steps away is on offer with the filter off, and a filtered seat
/// is offered nothing production does not offer.
#[test]
fn a_charge_anchors_on_an_adjacent_enemy_that_is_immune() {
    use goa2::engine::active::{
        ActiveEffect, AffectsFilter, DurationType, EffectScope, EffectType, Shape, create_effect,
    };
    let destinations = |filter: bool| -> (Option<Vec<Sel>>, Sel) {
        let (g, mut st) = brogan_with("mad_dash", Some(3), filter);
        let arien: EntityId = st.hero_entity(1);
        let scope = EffectScope {
            shape: Shape::Point,
            range: 0,
            origin: Some(arien),
            affects: AffectsFilter::SelfOnly,
        };
        let immune = ActiveEffect {
            source: arien,
            is_active: true,
            ..ActiveEffect::new(
                EffectType::ImmunityEnemyActions,
                scope,
                DurationType::ThisTurn,
            )
        };
        create_effect(&g, &mut st, immune);
        // The tile between them, two steps from Brogan: `brogan_with` put them on a straight line.
        let (me, there) = (
            g.board
                .tile(st.pos[st.hero_entity(0) as usize].unwrap())
                .hex,
            g.board.tile(st.pos[arien as usize].unwrap()).hex,
        );
        let step = (0..6)
            .find(|d| (0..3).fold(me, |h, _| h.neighbor(*d)) == there)
            .expect("a straight line");
        let anchor_side = Sel::Hex((0..2).fold(me, |h, _| h.neighbor(step)));
        if !menu(&g, &mut st).contains(&Sel::Action(Action::Attack)) {
            return (None, anchor_side);
        }
        submit_input(&mut st, Sel::Action(Action::Attack)).unwrap();
        process_stack(&g, &mut st);
        let request = st.request.clone().expect("the destination is asked");
        assert_eq!(request.kind, ReqKind::SelectHex);
        (Some(request.options), anchor_side)
    };
    let (off, anchor_side) = destinations(false);
    let off = off.expect("production offers the attack");
    assert!(off.contains(&anchor_side), "the immune hero still anchors");
    if let (Some(on), _) = destinations(true) {
        assert!(on.iter().all(|o| off.contains(o)));
    }
}

/// The text of a recorded game file of `tests/fixtures/traces/`.
fn recorded(name: &str) -> String {
    use std::io::Read;
    let path = format!("tests/fixtures/traces/{name}.jsonl.gz");
    let file = std::fs::File::open(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let mut text = String::new();
    flate2::read::GzDecoder::new(file)
        .read_to_string(&mut text)
        .unwrap_or_else(|e| panic!("{path}: {e}"));
    text
}

/// The games recorded on production's rules (`tools/conferencia/regravar_fixtures.py` on a production tree) hit the
/// two questions the fork never asked: NebKher's laugh and Gydion's cast with nothing castable. `tests/trace.rs`
/// replays them decision by decision, the offered options included, with the filter off.
#[test]
fn the_recorded_production_games_hit_the_laugh_and_the_gydion_cast() {
    let neb = recorded("nebkher-brogan");
    assert!(neb.contains("\"rules_version\":11"));
    assert!(neb.contains("Laugh diabolically?"));
    assert!(neb.contains("CONFIRM_PASSIVE"));
    let gydion = recorded("gydion-brogan");
    assert!(gydion.contains("\"rules_version\":11"));
    assert!(gydion.contains("Choose a prepared spell to cast"));
}

/// The fork's fast travel check on the performed-card menu (a cast spell here) is the bot filter's: production offers
/// Fast Travel there whether or not the hero has a safe zone; a filtered seat is not offered it with an enemy in its
/// zone. Production's own check on the turn's card menu stays in the rules.
#[test]
fn fast_travel_with_no_safe_zone_is_dropped_from_the_spell_menu_only_with_the_filter() {
    use goa2::engine::steps::spells::CastSpell;
    let actions = |filter: bool| {
        let (mut g, mut st) = game(&["Gydion"], &["Brogan"]);
        let retreat = g.heroes[0]
            .spells
            .clone()
            .find(|c| g.cards[*c as usize].effect_id == "expeditious_retreat")
            .unwrap();
        st.stack.push(Step::PrepareSpellbook.into());
        process_stack(&g, &mut st);
        // An enemy in Gydion's zone: no safe zone for a fast travel.
        let (me, brogan) = (st.hero_entity(0), st.hero_entity(1));
        let zone = g.board.tile(st.pos[me as usize].unwrap()).zone;
        let tile = (0..g.board.tiles.len() as u16)
            .find(|t| {
                g.board.tile(*t).zone == zone
                    && !g.board.tile(*t).terrain
                    && st.occupant[*t as usize].is_none()
            })
            .expect("a free tile in the zone");
        st.remove(brogan);
        st.place(brogan, tile);
        if filter {
            g.set_offer_filter([0]);
        }
        st.stack.push(
            Step::CastSpell(Box::new(CastSpell {
                allowed: vec![retreat],
                caster: 0,
            }))
            .into(),
        );
        process_stack(&g, &mut st);
        submit_input(&mut st, Sel::Card(retreat)).unwrap();
        process_stack(&g, &mut st);
        let request = st.request.clone().expect("the spell's menu");
        assert_eq!(request.kind, ReqKind::ChooseAction);
        request.options
    };
    assert!(actions(false).contains(&Sel::Action(Action::FastTravel)));
    assert!(!actions(true).contains(&Sel::Action(Action::FastTravel)));
}

/// Bain (red) holds Get Over Here as the card of the turn; Arien (blue) stands `at` tiles away in a
/// straight line, and Brogan is out of range. `filter`: the offer filter on for Bain.
fn bain_pulls(at: usize, filter: bool) -> (Game, State) {
    let (mut g, mut st) = game(&["Bain"], &["Arien", "Brogan"]);
    for team in 0..2 {
        for m in st.minions[team].clone() {
            if st.pos[m as usize].is_some() {
                st.remove(m);
            }
        }
    }
    let line = free_line(&g, &st, 8);
    let (me, arien, brogan): (EntityId, EntityId, EntityId) =
        (st.hero_entity(0), st.hero_entity(1), st.hero_entity(2));
    st.place(me, line[0]);
    st.place(arien, line[at]);
    st.place(brogan, line[7]);
    let card = card_by_effect(&g, 0, "get_over_here");
    st.heroes[0].hand.retain(|c| *c != card);
    st.heroes[0].current = Some(card);
    st.cards[card as usize].facedown = false;
    if filter {
        g.set_offer_filter([0]);
    }
    (g, st)
}

/// A skill that moves nothing is not worth asking for: Get Over Here on a unit that is already adjacent
/// pulls it zero hexes. The offer filter does not offer the skill then; production, and a seat without the
/// filter, still do. A unit one hex further away brings the skill back.
#[test]
fn a_skill_that_pulls_nothing_is_not_offered_to_a_bot_seat() {
    let skill = Sel::Action(Action::Skill);
    // Only an adjacent unit in range (the other is out of range): the pull moves nothing.
    let (g, mut st) = bain_pulls(1, true);
    assert!(
        !menu(&g, &mut st).contains(&skill),
        "adjacent: nothing to pull"
    );
    // Production's menu and a seat without the filter: the skill is there.
    let (g, mut st) = bain_pulls(1, false);
    assert!(menu(&g, &mut st).contains(&skill), "filter off");
    // One more hex away: the pull moves it one hex.
    let (g, mut st) = bain_pulls(2, true);
    assert!(menu(&g, &mut st).contains(&skill), "two hexes away");
    // The switch that follows the fork's filter: the skill has a target to choose, so it is offered.
    let (mut g, mut st) = bain_pulls(1, true);
    g.idle_skills_hidden = false;
    assert!(menu(&g, &mut st).contains(&skill), "fork's filter");
    // A copy that the bot plays forward (a search simulation, a rehearsal) keeps the cheap test, which
    // asks for something to choose: the net-effect one runs on the real menu only.
    let (g, mut st) = bain_pulls(1, true);
    st.in_simulation = true;
    assert!(menu(&g, &mut st).contains(&skill), "in a simulation");
}

/// Tali (red) holds `effect` as the card of the turn, with the offer filter on for her. Arien (blue) stands
/// next to her (`near`) or far away. When near, direction 0 of the shift leads into Tali herself, who does not
/// move, so the first direction does nothing and some other direction moves him.
fn tali_shifts(effect: &str, near: bool) -> (Game, State) {
    let (mut g, mut st) = game(&["Tali"], &["Arien"]);
    for team in 0..2 {
        for m in st.minions[team].clone() {
            if st.pos[m as usize].is_some() {
                st.remove(m);
            }
        }
    }
    let free = |g: &Game, st: &State, t: u16| {
        st.occupant[t as usize].is_none() && !g.board.tile(t).terrain
    };
    let beside = |g: &Game, t: u16, dir: usize| g.board.tile_at(g.board.tile(t).hex.neighbor(dir));
    // Arien on the tile opposite to direction 0 of Tali's: his own direction 0 leads to her.
    let (tali, arien) = (0..g.board.tiles.len() as u16)
        .find_map(|tali| {
            let arien = beside(&g, tali, 3)?;
            let room = (1..6).any(|d| beside(&g, arien, d).is_some_and(|t| free(&g, &st, t)));
            (free(&g, &st, tali) && free(&g, &st, arien) && room).then_some((tali, arien))
        })
        .unwrap();
    let far = (0..g.board.tiles.len() as u16)
        .find(|&t| free(&g, &st, t) && g.board.tile(t).hex.distance(g.board.tile(tali).hex) > 6)
        .unwrap();
    let (me, enemy): (EntityId, EntityId) = (st.hero_entity(0), st.hero_entity(1));
    st.place(me, tali);
    st.place(enemy, if near { arien } else { far });
    let card = card_by_effect(&g, 0, effect);
    st.heroes[0].hand.retain(|c| *c != card);
    st.heroes[0].current = Some(card);
    st.cards[card as usize].facedown = false;
    g.set_offer_filter([0]);
    (g, st)
}

/// Cold Snap, Snowstorm and Blizzard: "choose a direction, move each enemy unit in radius 1 one space that
/// way, if able". The net-effect rehearsal has to try every direction, not only the first one that does not
/// stop: with the enemy next to Tali in a line that blocks direction 0, another direction moves him, so the
/// skill is offered (12/12, seed 34 of `bot/tests/blunder.rs`). With nobody in the radius it still is not.
#[test]
fn a_shift_is_offered_when_any_direction_moves_an_enemy() {
    let skill = Sel::Action(Action::Skill);
    for effect in ["cold_snap", "snowstorm", "blizzard"] {
        let (g, mut st) = tali_shifts(effect, true);
        assert!(
            menu(&g, &mut st).contains(&skill),
            "{effect}: enemy next to Tali"
        );
        let (g, mut st) = tali_shifts(effect, false);
        assert!(
            !menu(&g, &mut st).contains(&skill),
            "{effect}: nobody in the radius"
        );
    }
}
