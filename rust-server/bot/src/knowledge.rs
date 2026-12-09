//! O que se sabe em público das cartas de um herói inimigo: os baralhos que ele pode ter.
//!
//! Referência: `goa2/domain/card_knowledge.py` (`build_public_card_knowledge`,
//! `enumerate_static_loadout_hypotheses`) e `HeuristicAgent._public_target_loadouts`. Só o que o
//! risco de esquiva lê de um herói **inimigo** do bot: o nível, os itens, as cartas reveladas em
//! público (`HeroState::revealed`, gravado só com `Game::tracks_reveals`) e as cartas que já
//! foram para a mesa ou para o descarte, viradas para cima. Nunca a mão, a carta escondida nem o
//! baralho dele.
//!
//! Um baralho possível é a lista de cartas que ele pode ter na mão agora: as iniciais (nível I e
//! básicas), trocadas pelas de nível II e III que o nível dele permite, menos as já gastas.
//!
//! As hipóteses de upgrade (`hypotheses`) também servem ao sorteio do oculto (`determinize`), que
//! as pede com os três graus de condicionamento de itens do Python (`Items`) e na **mesma ordem**:
//! o `rng.choice` escolhe por posição, então a ordem da lista é parte do resultado.

use goa2::data::{Color, Stat, Tier};
use goa2::domain::state::{CardId, Game, State};

/// `_NONSTANDARD_HEROES`: heróis cujo baralho o upgrade comum não descreve.
const NONSTANDARD: [&str; 3] = ["Min", "Dodger", "Snorri"];

/// `_UPGRADE_COLORS`, na ordem fixa de uma vaga por cor.
const UPGRADE_COLORS: [Color; 3] = [Color::Red, Color::Blue, Color::Green];

/// `has_standard_loadout_provenance`: os itens e as cartas reveladas identificam o baralho do herói
/// (todos, menos `NONSTANDARD`).
pub(crate) fn has_standard_loadout(name: &str) -> bool {
    !NONSTANDARD.contains(&name)
}

/// Os baralhos possíveis do herói `h` (um por hipótese de upgrade) ou `None` quando o público
/// não sustenta nenhum: herói fora do padrão, nível fora de 1 a 8, carta revelada que nenhum
/// upgrade explica. Quem chama trata `None` como "incerteza mínima".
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
    // `_starting_ids`: o nível I e as básicas que não começam no baralho.
    let starting: Vec<CardId> = deck
        .clone()
        .filter(|&c| matches!(def(c).tier, Tier::Untiered | Tier::I) && !def(c).starts_in_deck)
        .collect();
    // `_publicly_unavailable_card_ids`: o que está na mesa ou no descarte, virado para cima.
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
            // Sai da lista o nível I da mesma cor do upgrade, e entra o upgrade.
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

/// `LoadoutHypothesis`: as cartas de upgrade ativas (nível II e III) e as que viraram item, cada
/// lista na ordem do id de texto da carta (o `sorted(str(card.id))` do Python).
pub(crate) struct Hypothesis {
    pub(crate) active: Vec<CardId>,
    pub(crate) items: Vec<CardId>,
}

/// Quanto o público condiciona as hipóteses pelos itens do herói (`hero.items`): os três usos de
/// `enumerate_static_loadout_hypotheses` no `determinize`.
#[derive(Copy, Clone, PartialEq, Eq, Debug)]
pub(crate) enum Items {
    /// `public_items=hero.items`: os itens das cartas viradas item somam exatamente os do herói.
    Exactly,
    /// `allow_extra_public_items=True`: o herói pode ter item que veio de efeito, então basta as
    /// cartas virarem item sem passar do que ele tem.
    AtMost,
    /// Sem `public_items`: todo caminho de upgrade do nível vale.
    Any,
}

/// `enumerate_static_loadout_hypotheses` do herói `h`: `items` diz como os itens dele limitam as
/// hipóteses e `reveals`, se as cartas reveladas em público também (`false` no Python é
/// `revealed_card_ids=()`). `None`: o herói não segue o upgrade comum. Vazio: nenhum upgrade bate
/// com o que o público viu. A lista sai ordenada como o `sorted(results)` do Python: por tupla de
/// ids de texto das ativas, depois das que viraram item.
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
    // As iniciais de cada cor de upgrade: nível I fora do baralho (a última de cada cor vale).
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
    // Cada estado: a carta de cada cor e as cartas que viraram item. Sem repetir (a ordem dos
    // upgrades não muda o resultado, o Python junta tudo num conjunto no fim).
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
    // Os itens públicos do herói, por atributo (o Python: `Counter(hero.items)` sem os zeros).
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
            // `all(count <= wanted[stat] for stat, count in counts.items())`: só os atributos
            // que as cartas dão item entram na conta.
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
    // O Python guarda cada lista em ordem de texto e ordena as hipóteses por ela: a ordem entra
    // no resultado do sorteio (`rng.choice(hypotheses)` escolhe por posição).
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

/// `_matches_reveals`: as cartas de nível II e III reveladas combinam com o caminho de upgrade
/// da hipótese (a de nível III tem de estar ativa; a de nível II, com a outra do par como item).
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
