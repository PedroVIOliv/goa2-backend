//! What is publicly known of an enemy hero's cards: the decks they may have.
//!
//! Reference: `goa2/domain/card_knowledge.py` (`build_public_card_knowledge`,
//! `enumerate_static_loadout_hypotheses`) and `HeuristicAgent._public_target_loadouts`. Only what the
//! dodge risk reads of an **enemy** hero of the bot: the level, the items, the cards revealed in
//! public (`HeroState::revealed`, recorded only with `Game::tracks_reveals`) and the cards that already
//! went to the table or to the discard, face up. Never the hand, the hidden card nor their
//! deck.
//!
//! A possible deck is the list of cards they may have in hand now: the initial ones (level I and
//! basic), swapped for the level II and III ones that their level allows, minus the ones already spent.
//!
//! The upgrade hypotheses (`hypotheses`) also serve the hidden draw (`determinize`), which
//! asks for them with Python's three degrees of item conditioning (`Items`) and in the **same order**:
//! `rng.choice` picks by position, so the list's order is part of the result.

use goa2::data::{Color, Stat, Tier};
use goa2::domain::state::{CardId, Game, State};

/// `_NONSTANDARD_HEROES`: heroes whose deck the ordinary upgrade does not describe.
const NONSTANDARD: [&str; 3] = ["Min", "Dodger", "Snorri"];

/// `_UPGRADE_COLORS`, in the fixed order of one slot per color.
const UPGRADE_COLORS: [Color; 3] = [Color::Red, Color::Blue, Color::Green];

/// `has_standard_loadout_provenance`: the items and the revealed cards identify the hero's deck
/// (all, except `NONSTANDARD`).
pub(crate) fn has_standard_loadout(name: &str) -> bool {
    !NONSTANDARD.contains(&name)
}

/// The possible decks of hero `h` (one per upgrade hypothesis) or `None` when the public
/// does not support any: a non-standard hero, a level outside 1 to 8, a revealed card that no
/// upgrade explains. The caller treats `None` as "minimal uncertainty".
pub fn public_loadouts(game: &Game, st: &State, h: u8) -> Option<Vec<Vec<CardId>>> {
    let hero = &game.heroes[h as usize];
    if !has_standard_loadout(&hero.name) {
        return None;
    }
    let hypotheses = hypotheses(game, st, h, Items::Exactly, true)?;
    if hypotheses.is_empty() {
        return None;
    }
    let deck = hero.deck.clone();
    let def = |c: CardId| &game.cards[c as usize];
    // `_starting_ids`: level I and the basics that do not start in the deck.
    let starting: Vec<CardId> = deck
        .clone()
        .filter(|&c| matches!(def(c).tier, Tier::Untiered | Tier::I) && !def(c).starts_in_deck)
        .collect();
    // `_publicly_unavailable_card_ids`: what is on the table or in the discard, face up.
    let hs = &st.heroes[h as usize];
    let visible = hs
        .played
        .iter()
        .flatten()
        .chain(hs.discard.iter())
        .chain(hs.current.iter())
        .chain(hs.extra.iter())
        .filter(|&&c| !st.cards[c as usize].facedown);
    let unavailable: Vec<CardId> = visible.copied().collect();
    let mut loadouts = Vec::with_capacity(hypotheses.len());
    for hypothesis in &hypotheses {
        let mut active = starting.clone();
        for &upgraded in &hypothesis.active {
            // The level I of the same color as the upgrade leaves the list, and the upgrade enters.
            active.retain(|&c| !(def(c).tier == Tier::I && def(c).color == def(upgraded).color));
            if !active.contains(&upgraded) {
                active.push(upgraded);
            }
        }
        active.retain(|c| !unavailable.contains(c));
        loadouts.push(active);
    }
    Some(loadouts)
}

/// `LoadoutHypothesis`: the active upgrade cards (level II and III) and the ones that became an item, each
/// list in the order of the card's text id (Python's `sorted(str(card.id))`).
pub(crate) struct Hypothesis {
    pub(crate) active: Vec<CardId>,
    pub(crate) items: Vec<CardId>,
}

/// How much the public conditions the hypotheses by the hero's items (`hero.items`): the three uses of
/// `enumerate_static_loadout_hypotheses` in `determinize`.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) enum Items {
    /// `public_items=hero.items`: the items of the cards turned into items add up exactly to the hero's.
    Exactly,
    /// `allow_extra_public_items=True`: the hero may have an item that came from an effect, so it is enough that the
    /// cards turn into items without exceeding what they have.
    AtMost,
    /// Without `public_items`: every upgrade path of the level is valid.
    Any,
}

/// `enumerate_static_loadout_hypotheses` of hero `h`: `items` says how their items limit the
/// hypotheses and `reveals`, whether the cards revealed in public do too (`false` in Python is
/// `revealed_card_ids=()`). `None`: the hero does not follow the ordinary upgrade. Empty: no upgrade matches
/// what the public saw. The list comes out sorted like Python's `sorted(results)`: by tuple of
/// text ids of the active ones, then of the ones that became items.
pub(crate) fn hypotheses(
    game: &Game,
    st: &State,
    h: u8,
    items: Items,
    reveals: bool,
) -> Option<Vec<Hypothesis>> {
    let level = st.heroes[h as usize].level;
    if !(1..=8).contains(&level) {
        return None;
    }
    let upgrades = (level - 1).min(6);
    let deck = game.heroes[h as usize].deck.clone();
    let def = |c: CardId| &game.cards[c as usize];
    // The initial ones of each upgrade color: level I outside the deck (the last of each color counts).
    let mut start = [None::<CardId>; 3];
    for c in deck.clone() {
        let d = def(c);
        if d.tier == Tier::I
            && !d.starts_in_deck
            && let Some(slot) = UPGRADE_COLORS.iter().position(|&col| Some(col) == d.color)
        {
            start[slot] = Some(c);
        }
    }
    let start = [start[0]?, start[1]?, start[2]?];
    let tier_number = |c: CardId| match def(c).tier {
        Tier::I => 1,
        Tier::Ii => 2,
        _ => 3,
    };
    // Each state: each color's card and the cards that became items. Without repeats (the order of the
    // upgrades does not change the result, Python gathers everything in a set at the end).
    let mut states: Vec<([CardId; 3], Vec<CardId>)> = vec![(start, Vec::new())];
    for _ in 0..upgrades {
        let mut next: Vec<([CardId; 3], Vec<CardId>)> = Vec::new();
        for (current, items) in &states {
            let minimum = current.iter().map(|&c| tier_number(c)).min()?;
            let target = match minimum + 1 {
                2 => Tier::Ii,
                3 => Tier::Iii,
                _ => continue,
            };
            for (slot, &old) in current.iter().enumerate() {
                if tier_number(old) != minimum {
                    continue;
                }
                let color = UPGRADE_COLORS[slot];
                let pair: Vec<CardId> = deck
                    .clone()
                    .filter(|&c| def(c).color == Some(color) && def(c).tier == target)
                    .collect();
                if pair.len() != 2 {
                    continue;
                }
                for (chosen, item) in [(pair[0], pair[1]), (pair[1], pair[0])] {
                    let mut updated = *current;
                    updated[slot] = chosen;
                    let mut items = items.clone();
                    items.push(item);
                    items.sort_unstable();
                    let state = (updated, items);
                    if !next.contains(&state) {
                        next.push(state);
                    }
                }
            }
        }
        states = next;
        if states.is_empty() {
            return None;
        }
    }
    // The hero's public items, by attribute (Python: `Counter(hero.items)` without the zeros).
    let mut wanted = [0i32; 6];
    for &(stat, n) in &st.heroes[h as usize].items {
        wanted[stat_slot(stat)] += i32::from(n);
    }
    let revealed: &[CardId] = if reveals {
        &st.heroes[h as usize].revealed
    } else {
        &[]
    };
    let mut out: Vec<Hypothesis> = Vec::new();
    for (current, hypothesis_items) in states {
        let mut counts = [0i32; 6];
        for &i in &hypothesis_items {
            if let Some(stat) = def(i).item {
                counts[stat_slot(stat)] += 1;
            }
        }
        let fits = match items {
            Items::Any => true,
            Items::Exactly => counts == wanted,
            // `all(count <= wanted[stat] for stat, count in counts.items())`: only the attributes
            // that the cards give as items enter the count.
            Items::AtMost => {
                counts == wanted || counts.iter().zip(wanted).all(|(&c, w)| c == 0 || c <= w)
            }
        };
        if !fits {
            continue;
        }
        let mut active: Vec<CardId> = current
            .iter()
            .copied()
            .filter(|&c| def(c).tier != Tier::I)
            .collect();
        active.sort_unstable();
        let hypothesis = Hypothesis {
            active,
            items: hypothesis_items,
        };
        if matches_reveals(game, h, &hypothesis, revealed) && !out_has(&out, &hypothesis) {
            out.push(hypothesis);
        }
    }
    // Python keeps each list in text order and sorts the hypotheses by it: the order enters
    // the draw's result (`rng.choice(hypotheses)` picks by position).
    let text = |c: &CardId| &game.cards[*c as usize].id;
    for hypothesis in &mut out {
        hypothesis
            .active
            .sort_unstable_by(|a, b| text(a).cmp(text(b)));
        hypothesis
            .items
            .sort_unstable_by(|a, b| text(a).cmp(text(b)));
    }
    out.sort_by(|a, b| {
        a.active
            .iter()
            .map(text)
            .cmp(b.active.iter().map(text))
            .then_with(|| a.items.iter().map(text).cmp(b.items.iter().map(text)))
    });
    Some(out)
}

fn out_has(out: &[Hypothesis], h: &Hypothesis) -> bool {
    out.iter()
        .any(|o| o.active == h.active && o.items == h.items)
}

fn stat_slot(s: Stat) -> usize {
    match s {
        Stat::Attack => 0,
        Stat::Defense => 1,
        Stat::Movement => 2,
        Stat::Initiative => 3,
        Stat::Range => 4,
        Stat::Radius => 5,
    }
}

/// `_matches_reveals`: the revealed level II and III cards match the hypothesis's upgrade path
/// (the level III one has to be active; the level II one, with the other of the pair as an item).
fn matches_reveals(game: &Game, h: u8, hypothesis: &Hypothesis, revealed: &[CardId]) -> bool {
    let deck = game.heroes[h as usize].deck.clone();
    let def = |c: CardId| &game.cards[c as usize];
    for &c in revealed {
        if !deck.contains(&c) {
            continue;
        }
        match def(c).tier {
            Tier::Iii => {
                if !hypothesis.active.contains(&c) {
                    return false;
                }
            }
            Tier::Ii => {
                let others_are_items = deck
                    .clone()
                    .filter(|&o| o != c && def(o).color == def(c).color && def(o).tier == Tier::Ii)
                    .all(|o| hypothesis.items.contains(&o));
                if !others_are_items {
                    return false;
                }
            }
            _ => {}
        }
    }
    true
}
