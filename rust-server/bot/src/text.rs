//! A leitura do texto das cartas: o que a carta faz aqui, sem jogá-la.
//!
//! Referência: `heuristic_agent.py` (`_text_open`, `_walk_text`, `_opens_plainly`,
//! `_attack_target_rules`, `_copied_primary_card`, `_skill_changes_nothing`, `_enemies_may_open`,
//! `_castable_spells`, `_step_attack_targets`, `_range_bound`, `_card_steps`, `_hero_card`).
//!
//! O texto de uma carta é a lista de passos que o motor monta para ela (`effects::try_get_steps`).
//! O bot o percorre sobre uma cópia do estado, com um contexto à parte: os passos que só escrevem
//! no contexto rodam, as escolhas rodam numa cópia (`probe::resolve_alone`) e, com o que ofereceram,
//! o texto segue por cada opção. Onde o Python reconhece um passo por classe (`isinstance`), aqui
//! é a variante de `Step`; quem não é nenhuma das lidas conta como "faz alguma coisa".

use crate::thumb::{Thumb, face_up, hero_positions, hex};
use goa2::data::Action;
use goa2::domain::state::{CardId, EntityId, Game, State};
use goa2::effects::{self, compute_card_stats};
use goa2::engine::context::{Ctx, Key, Val};
use goa2::engine::filters::{Cand, Filter};
use goa2::engine::probe::resolve_alone;
use goa2::engine::steps::selection::TargetType;
use goa2::engine::steps::{Step, spells};
use goa2::engine::topology;
use goa2::engine::{Frame, Sel, UnitRef, rules};

/// `_PICK_LOOKAHEAD`: quantos passos depois da escolha se leem (o resto de uma carta é um punhado,
/// e então vêm os do turno).
const PICK_LOOKAHEAD: usize = 15;

/// A exceção do Python que `_text_open` engole (`int(inf)` numa distância sem caminho): a leitura
/// inteira vira "não lido".
struct Raised;

type Walk = Result<bool, Raised>;

/// `_ENEMY_CONDITION_SKILLS`: a habilidade que depende de heróis inimigos, que agem antes do herói
/// e podem ligar a condição até a vez dele. O valor é a parte da condição que é do próprio herói.
#[derive(Copy, Clone)]
enum Own {
    /// Nenhuma parte própria: aberta.
    Always,
    /// `_enraged`.
    Enraged,
    /// `_rune_active`.
    Rune,
}

fn enemy_condition_skill(id: &str) -> Option<Own> {
    Some(match id {
        "death_seeker" | "death_trap" | "dark_ritual" | "darker_ritual" | "darkest_ritual"
        | "necromancy" | "necromastery" | "make_a_stand" | "hold_ground" | "battle_ready"
        | "close_support" | "covering_fire" | "decoy" | "true_grit" | "die_hard"
        | "devoted_followers" | "time_capsule" => Own::Always,
        "sniff_out" | "eyes_on_the_prey" | "apex_predator" => Own::Enraged,
        "runetrap" | "runebomb" => Own::Rune,
        _ => return None,
    })
}

/// `_range_bound`: o menor `max_range` fixo dos filtros de alcance a partir de quem age.
fn range_bound(filters: &[Filter]) -> Option<i32> {
    filters
        .iter()
        .filter_map(|f| match f {
            Filter::Range(r)
                if r.max_key.is_none()
                    && r.origin == UnitRef::Actor
                    && r.origin_hex_key.is_none() =>
            {
                r.max
            }
            _ => None,
        })
        .min()
}

/// `_opens_plainly`: o texto abre com um ataque sem regras de mira a mais (a conta de alcance
/// diz tudo) ou com uma ação que não é uma escolha (sempre aberta).
fn opens_plainly(frame: &Frame) -> bool {
    if frame.base.active_if.is_some() || frame.base.skip_if.is_some() {
        return false;
    }
    match &frame.step {
        Step::AttackSequence(a) => a.target_id_key.is_none() && a.target_filters.is_empty(),
        // Uma contagem só alimenta uma condição (Blend Into Shadows: terreno ao lado).
        Step::Select(_)
        | Step::MultiSelect(_)
        | Step::CastSpell(_)
        | Step::PerformPrimaryAction { .. }
        | Step::SetContextFlag { .. }
        | Step::CheckContextCondition { .. }
        | Step::Count(_) => false,
        _ => true,
    }
}

/// O primeiro passo do texto como o Python o vê. O motor monta o raio das fichas do Glitch do
/// Unstable Timeline num passo à parte (`UtRadius`), que o Python embute nos filtros do passo
/// seguinte; esse passo de contabilidade não conta como o começo do texto.
fn first_step(steps: &[Frame]) -> Option<&Frame> {
    steps.iter().find(|f| {
        !matches!(
            f.step,
            Step::SetContextFlag {
                key: Key::UtRadius,
                ..
            }
        )
    })
}

/// `card.current_effect_id is not None`: virada para baixo, a carta não mostra o efeito.
fn has_effect_id(game: &Game, st: &State, card: CardId) -> bool {
    !st.cards[card as usize].facedown && !game.cards[card as usize].effect_id.is_empty()
}

impl Thumb {
    /// `_card_steps`: os passos do texto da carta, ou `None` (sem efeito registrado, ou um texto
    /// que ainda não está portado).
    pub(crate) fn card_steps(
        &self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
    ) -> Option<Vec<Frame>> {
        game.effect(card)?;
        effects::try_get_steps(game, st, hero, card)
    }

    /// `_attack_target_rules`: os filtros de mira de cada ataque do texto da carta: os extras do
    /// próprio ataque (Snipe: no alcance máximo e em linha reta) ou os da primeira escolha, quando
    /// ela escolhe o alvo (Blink Strike: um inimigo adjacente com casa vazia atrás). O alvo é legal
    /// se passa os de algum ataque. `None`: nada a somar à conta de alcance.
    pub(crate) fn attack_target_rules(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
    ) -> Option<Vec<Vec<Filter>>> {
        if !has_effect_id(game, st, card) || self.memos.target_rules[card as usize] == Some(false) {
            return None;
        }
        let steps = self.card_steps(game, st, hero, card)?;
        let first = steps.first().map(|f| &f.step);
        let mut rules: Vec<Vec<Filter>> = Vec::new();
        for frame in &steps {
            let Step::AttackSequence(a) = &frame.step else {
                continue;
            };
            match (a.target_id_key, first) {
                (None, _) => rules.push(a.target_filters.clone()),
                (Some(key), Some(Step::Select(s)))
                    if s.target == TargetType::Unit && s.output_key == key =>
                {
                    rules.push(s.filters.clone());
                }
                // Escolhido de outro jeito: a conta de alcance vale.
                _ => rules.push(Vec::new()),
            }
        }
        let has_rules = !rules.is_empty() && rules.iter().all(|r| !r.is_empty());
        self.memos.target_rules[card as usize] = Some(has_rules);
        has_rules.then_some(rules)
    }

    /// `_text_open`: o texto da carta tem o que fazer aqui? É o ensaio do menu do motor
    /// (`goa2.engine.probe`) lido na posição viva, sem copiar o jogo: o texto é percorrido até a
    /// primeira decisão (aberto) ou até uma escolha obrigatória sem o que escolher (fechado); cada
    /// modo de um "escolha um" é percorrido à parte (aberto se algum for), uma escola de feitiços
    /// é aberta se algum feitiço pronto for, e um ataque depois de "você pode se mover" precisa de
    /// um alvo ao alcance do movimento. Um passo que muda o jogo conta como aberto. `spells_out`
    /// recebe os feitiços lançáveis. `None`: o texto não pôde ser montado, ou não acrescenta nada
    /// à conta rápida (abre com um ataque simples ou uma ação).
    pub(crate) fn text_open(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        spells_out: Option<&mut Vec<CardId>>,
    ) -> Option<bool> {
        let out = self.text_open_untraced(game, st, hero, card, spells_out);
        // Só a decisão de fora é gravada: a leitura dentro de um ensaio não entra no rastro.
        if self.depth == 0
            && let Some(trace) = self.text_trace.as_mut()
        {
            trace.push((card, out));
        }
        out
    }

    fn text_open_untraced(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
        mut spells_out: Option<&mut Vec<CardId>>,
    ) -> Option<bool> {
        let primary = rules::current_primary(game, st, card);
        let skill = matches!(primary, Some(Action::Skill | Action::DefenseSkill));
        if !has_effect_id(game, st, card)
            || (self.memos.plain[card as usize] == Some(true) && !skill)
        {
            return None;
        }
        let steps = self.card_steps(game, st, hero, card)?;
        if let Some(first) = first_step(&steps) {
            let plain = opens_plainly(first);
            self.memos.plain[card as usize] = Some(plain);
            if plain {
                return if skill && self.skill_changes_nothing(game, st, hero, &steps) {
                    Some(false)
                } else {
                    None
                };
            }
        }
        // As escolhas medem a partir de quem age, como no jogo, e do contexto vazio.
        let me = st.hero_entity(hero);
        let mut work = st.clone();
        work.current_actor = Some(me);
        work.ctx = Ctx::default();
        if let Some(action) = primary {
            // Como o motor põe: as escolhas de alvo já aplicam a imunidade a ataque.
            let action = if action == Action::DefenseSkill {
                Action::Skill
            } else {
                action
            };
            work.ctx.push_action_context(action, card, me);
        }
        self.walk_text(
            game,
            hero,
            card,
            &steps,
            0,
            &mut work,
            &mut spells_out,
            None,
        )
        .ok()
    }

    /// `_walk_text`. `reach`: passou por um "você pode se mover", que anda até esta distância.
    #[allow(clippy::too_many_arguments)] // os argumentos do Python
    fn walk_text(
        &mut self,
        game: &Game,
        hero: u8,
        card: CardId,
        steps: &[Frame],
        start: usize,
        work: &mut State,
        spells_out: &mut Option<&mut Vec<CardId>>,
        mut reach: Option<i32>,
    ) -> Walk {
        for (i, frame) in steps.iter().enumerate().skip(start) {
            if frame.should_skip(&work.ctx) {
                continue;
            }
            match &frame.step {
                // Só escrevem no contexto.
                Step::SetContextFlag { .. }
                | Step::CheckContextCondition { .. }
                | Step::Count(_) => {
                    work.ctx = resolve_alone(game, work, frame).state.ctx;
                    continue;
                }
                Step::AttackSequence(a) => {
                    if a.target_id_key.is_some() {
                        return Ok(true); // o alvo saiu de uma escolha anterior
                    }
                    return Ok(!self
                        .step_attack_targets(game, work, hero, card, a, reach.unwrap_or(0))
                        .is_empty());
                }
                _ => {}
            }
            if reach.is_some() {
                return Ok(true); // depois do movimento vem algo que não é um ataque
            }
            if let Step::Select(s) = &frame.step {
                let labelled = s.number_options.iter().any(|n| !n.1.is_empty());
                if s.target == TargetType::Number && labelled && !s.number_options.is_empty() {
                    self.covered(|c| {
                        c.hit(format!("numbered_modes:{}", game.cards[card as usize].id))
                    });
                    for &(n, _) in s.number_options.iter() {
                        let mut branch = work.clone();
                        branch.ctx.set(s.output_key, Val::Int(n));
                        if self.walk_text(
                            game,
                            hero,
                            card,
                            steps,
                            i + 1,
                            &mut branch,
                            spells_out,
                            None,
                        )? {
                            return Ok(true);
                        }
                    }
                    return Ok(false);
                }
                if s.target == TargetType::Hex
                    && frame.base.optional
                    && let Some(bound) = range_bound(&s.filters)
                {
                    // "Você pode se mover": ele nunca fecha o texto; só importa até onde alcança
                    // (limitado pela regra de alcance, sem listar o tabuleiro).
                    reach = Some(bound);
                    continue;
                }
            }
            if matches!(frame.step, Step::Select(_) | Step::MultiSelect(_)) {
                let tried = resolve_alone(game, work, frame);
                if tried.result.abort {
                    return Ok(false);
                }
                let options: Vec<Sel> = tried.offered().to_vec();
                let asked = tried.result.asked && !options.is_empty();
                // O que o passo escreveu no contexto vale para os seguintes.
                work.ctx = tried.state.ctx;
                if !asked {
                    continue; // nada a escolher e opcional, ou escolhido sozinho
                }
                if let Step::Select(s) = &frame.step {
                    if matches!(s.target, TargetType::Unit | TargetType::UnitOrToken) {
                        // Segue com cada escolha: o que vem depois pode precisar dela (Phantasmal
                        // Warrior: uma Ilusão no alcance, depois uma casa ao lado de um herói
                        // inimigo que ela alcança).
                        for option in options {
                            let Sel::Entity(e) = option else { continue };
                            let mut branch = work.clone();
                            branch.ctx.set(s.output_key, Val::Entity(e));
                            if self.walk_text(
                                game,
                                hero,
                                card,
                                steps,
                                i + 1,
                                &mut branch,
                                spells_out,
                                reach,
                            )? {
                                return Ok(true);
                            }
                        }
                        return Ok(false);
                    }
                    if s.target != TargetType::Hex {
                        return Ok(true);
                    }
                } else {
                    return Ok(true);
                }
                // Uma escolha de casa: o alcance do que vem depois é até a casa mais longe.
                let mut farthest = 0;
                for p in hero_positions(game, work, hero) {
                    for option in &options {
                        let Sel::Hex(h) = option else { continue };
                        let d = topology::distance(game, work, hex(game, p), *h, &[]);
                        if d == topology::INF {
                            return Err(Raised); // `int(inf)`
                        }
                        farthest = farthest.max(d);
                    }
                }
                reach = Some(farthest);
                continue;
            }
            match &frame.step {
                Step::CastSpell(c) => {
                    let castable = self.castable_spells(game, work, hero, &c.allowed);
                    if let Some(out) = spells_out.as_mut() {
                        out.extend(castable.iter().copied());
                    }
                    self.covered(|c| c.hit("castable_spells"));
                    return Ok(!castable.is_empty());
                }
                Step::PerformPrimaryAction { card_key, .. } => {
                    let Some(performed) = hero_card(work, hero, work.ctx.get(*card_key)) else {
                        continue; // sem carta para executar: não faz nada
                    };
                    self.covered(|c| {
                        c.hit(format!("perform_primary:{}", game.cards[card as usize].id))
                    });
                    let action = rules::current_primary(game, work, performed);
                    if action == Some(Action::Attack) {
                        // Sem alvo, só o Clear no lugar (quando há o que limpar).
                        let me = work.hero_entity(hero);
                        let range = compute_card_stats(game, work, me, performed).range;
                        let targets =
                            self.legal_attack_targets(game, work, hero, performed, range, true);
                        return Ok(!targets.is_empty()
                            || goa2::engine::steps::cards::replacement_action(
                                game,
                                work,
                                hero,
                                performed,
                                Action::Attack,
                            )
                            .is_some());
                    }
                    if action != Some(Action::Skill) {
                        return Ok(true);
                    }
                    let work_ref: &State = work;
                    return Ok(self.text_open(game, work_ref, hero, performed, None) != Some(false));
                }
                _ => {}
            }
            // Num ataque o ataque é o ponto: segue lendo até ele.
            if rules::current_primary(game, work, card) == Some(Action::Attack) {
                continue;
            }
            return Ok(true); // uma habilidade que muda o jogo faz alguma coisa
        }
        // Lido até o fim: uma habilidade em que todo passo ficou desligado ("se você está ao lado
        // de terreno", "se enfurecido") não faz nada aqui. A Blend Into Shadows do Tigerclaw longe
        // de terreno era jogada como habilidade em 141 de 310 vezes.
        if reach.is_some()
            || !matches!(
                rules::current_primary(game, work, card),
                Some(Action::Skill | Action::DefenseSkill)
            )
        {
            return Ok(true);
        }
        Ok(self.enemies_may_open(game, work, hero, card))
    }

    /// `_pick_closes_the_text`, na hora da ação: escolher `picked` deixa o resto da carta sem nada a
    /// fazer (um passo obrigatório sem o que escolher)? Lido sobre cópias dos passos que esperam
    /// debaixo do que pergunta, como o planejamento lê o texto inteiro (`walk_text`). Um erro do
    /// motor mantém a nota simples: nunca derruba.
    pub(crate) fn pick_closes_the_text(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        picked: EntityId,
    ) -> bool {
        let Some((top, below)) = st.stack.split_last() else {
            return false;
        };
        let key = match &top.step {
            Step::Select(s) => s.output_key,
            Step::MultiSelect(m) => m.output_key,
            _ => return false,
        };
        let Some(card) = st.performing_card(hero) else {
            return false;
        };
        let rest: Vec<Frame> = below.iter().rev().take(PICK_LOOKAHEAD).cloned().collect();
        let mut work = st.clone();
        work.ctx.set(key, Val::Entity(picked));
        matches!(
            self.walk_text(game, hero, card, &rest, 0, &mut work, &mut None, None),
            Ok(false)
        )
    }

    /// `_step_attack_targets`: os alvos de um ataque do texto, de onde o herói está ou, depois de
    /// um movimento de até `reach`, mais ou menos ao alcance dele (aí as regras a mais do ataque,
    /// que medem do herói, não são lidas).
    fn step_attack_targets(
        &self,
        game: &Game,
        work: &State,
        hero: u8,
        card: CardId,
        step: &goa2::engine::combat::AttackSequence,
        reach: i32,
    ) -> Vec<(EntityId, EntityId)> {
        let mut legal = self.range_attack_targets(game, work, hero, card, step.range + reach);
        if reach != 0 || step.target_filters.is_empty() {
            return legal;
        }
        legal.retain(|&(_, target)| {
            Filter::all_pass(&step.target_filters, game, work, Cand::Entity(target))
        });
        legal
    }

    /// `_castable_spells`: os feitiços preparados que uma carta de escola pode lançar e que têm o
    /// que fazer aqui (o motor não oferece o feitiço cuja primeira escolha está vazia).
    fn castable_spells(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        allowed: &[CardId],
    ) -> Vec<CardId> {
        let Some(owner) = game.spellbook_owner() else {
            return Vec::new();
        };
        let prepared: Vec<CardId> = spells::prepared(game, st, owner)
            .into_iter()
            .filter(|c| allowed.contains(c))
            .collect();
        let mut out = Vec::new();
        for spell in prepared {
            // Pronto no livro, o feitiço está virado para baixo; lançado, é lido virado para cima.
            let view = face_up(st, spell);
            if game.cards[spell as usize].id == "wish"
                || self.text_open(game, &view, hero, spell, None) != Some(false)
            {
                out.push(spell);
            }
        }
        out
    }

    /// `_copied_primary_card`: a carta resolvida cuja ação primária o texto desta executa (Reload!).
    pub(crate) fn copied_primary_card(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        card: CardId,
    ) -> Option<CardId> {
        if !has_effect_id(game, st, card) || self.memos.copies[card as usize] == Some(false) {
            return None;
        }
        let steps = self.card_steps(game, st, hero, card)?;
        let mut flags: Vec<(Key, &Val)> = Vec::new();
        let mut copies: Vec<Key> = Vec::new();
        for frame in &steps {
            match &frame.step {
                Step::SetContextFlag { key, value } => {
                    match flags.iter_mut().find(|(k, _)| k == key) {
                        Some(slot) => slot.1 = value,
                        None => flags.push((*key, value)),
                    }
                }
                Step::PerformPrimaryAction { card_key, .. } => copies.push(*card_key),
                _ => {}
            }
        }
        self.memos.copies[card as usize] = Some(!copies.is_empty());
        let copied = copies.iter().find_map(|k| {
            let (_, value) = flags.iter().find(|(key, _)| key == k)?;
            match value {
                Val::Card(c) => Some(*c),
                _ => None,
            }
        })?;
        self.covered(|c| c.hit(format!("copied_primary:{}", game.cards[card as usize].id)));
        let hs = &st.heroes[hero as usize];
        hs.played
            .iter()
            .flatten()
            .chain(hs.discard.iter())
            .copied()
            .find(|&c| c == copied)
    }

    /// `_skill_changes_nothing`: um texto de habilidade só de passos automáticos, nenhum dos quais
    /// muda o jogo aqui, tentados um a um numa cópia (o Crowd Control da Razzle com uma peça só
    /// não tira ninguém). Qualquer escolha, ataque, condição, pedido ou expansão conta como fazer
    /// alguma coisa.
    fn skill_changes_nothing(
        &mut self,
        game: &Game,
        st: &State,
        hero: u8,
        steps: &[Frame],
    ) -> bool {
        for frame in steps {
            if matches!(frame.step, Step::AttackSequence(_)) || !opens_plainly(frame) {
                return false;
            }
            let mut trial = st.clone();
            trial.current_actor = Some(st.hero_entity(hero));
            trial.ctx = Ctx::default();
            let tried = resolve_alone(game, &trial, frame);
            let r = &tried.result;
            if r.asked || !r.new_steps.is_empty() || r.abort {
                return false;
            }
            if game_fields_differ(&tried.state, st) {
                return false;
            }
        }
        self.covered(|c| c.hit("skill_changes_nothing"));
        true
    }

    /// `_enemies_may_open`: a habilidade cuja condição depende de heróis inimigos pode abrir até a
    /// vez do herói, então a leitura de agora não a fecha.
    fn enemies_may_open(&mut self, game: &Game, st: &State, hero: u8, card: CardId) -> bool {
        match enemy_condition_skill(&game.cards[card as usize].id) {
            None => false,
            Some(Own::Always) => {
                self.covered(|c| {
                    c.hit(format!(
                        "enemies_may_open:always:{}",
                        game.cards[card as usize].id
                    ))
                });
                true
            }
            Some(Own::Enraged) => {
                let open = effects::is_enraged(game, st, hero);
                self.covered(|c| {
                    c.hit(format!(
                        "enemies_may_open:enraged:{}:{open}",
                        game.cards[card as usize].id
                    ))
                });
                open
            }
            Some(Own::Rune) => {
                let open = effects::turn_rune_active(game, st, card);
                self.covered(|c| {
                    c.hit(format!(
                        "enemies_may_open:rune:{}:{open}",
                        game.cards[card as usize].id
                    ))
                });
                open
            }
        }
    }
}

/// `_hero_card`: a carta do herói, resolvida, descartada ou na mão, com este id.
fn hero_card(st: &State, hero: u8, id: Option<&Val>) -> Option<CardId> {
    let Some(&Val::Card(c)) = id else {
        return None;
    };
    let hs = &st.heroes[hero as usize];
    hs.played
        .iter()
        .flatten()
        .chain(hs.discard.iter())
        .chain(hs.hand.iter())
        .any(|&x| x == c)
        .then_some(c)
}

/// O que um passo de habilidade pode mudar (`_GAME_FIELDS`): onde estão as unidades, os efeitos,
/// os marcadores, as fichas e os times. Comparar o resto (pilha, contexto, pedido) é só
/// contabilidade.
fn game_fields_differ(after: &State, before: &State) -> bool {
    after.pos != before.pos
        || after.markers != before.markers
        || after.minions != before.minions
        || after.heroes[..] != before.heroes[..]
        || after.active_effects.len() != before.active_effects.len()
        || (!after.active_effects.is_empty()
            && format!("{:?}", after.active_effects) != format!("{:?}", before.active_effects))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `_ENEMY_CONDITION_SKILLS` do Python (`heuristic_agent.py`), transcrita à parte: as listas
    /// fixas por id são o que as partidas gravadas só cobrem em parte (a conferência vê 9 das 22).
    const EXPECTED: [(&str, u8); 22] = [
        ("death_seeker", 0),
        ("death_trap", 0),
        ("dark_ritual", 0),
        ("darker_ritual", 0),
        ("darkest_ritual", 0),
        ("necromancy", 0),
        ("necromastery", 0),
        ("make_a_stand", 0),
        ("hold_ground", 0),
        ("battle_ready", 0),
        ("close_support", 0),
        ("covering_fire", 0),
        ("decoy", 0),
        ("true_grit", 0),
        ("die_hard", 0),
        ("devoted_followers", 0),
        ("time_capsule", 0),
        ("sniff_out", 1),
        ("eyes_on_the_prey", 1),
        ("apex_predator", 1),
        ("runetrap", 2),
        ("runebomb", 2),
    ];

    #[test]
    fn the_enemy_condition_skills_are_the_pythons_and_name_real_cards() {
        let heroes = goa2::data::heroes().expect("heróis");
        let mut ids: Vec<&str> = Vec::new();
        for h in &heroes {
            let cards = h
                .deck
                .iter()
                .chain(&h.spells)
                .chain(h.ultimate_card.as_ref());
            ids.extend(cards.map(|c| c.id.as_str()));
        }
        for (id, kind) in EXPECTED {
            assert!(ids.contains(&id), "{id} não é uma carta dos dados");
            let got = match enemy_condition_skill(id) {
                Some(Own::Always) => 0,
                Some(Own::Enraged) => 1,
                Some(Own::Rune) => 2,
                None => panic!("{id} falta na lista"),
            };
            assert_eq!(got, kind, "{id}");
        }
        // Nenhuma carta a mais do que a do Python.
        let extra: Vec<&&str> = ids
            .iter()
            .filter(|id| enemy_condition_skill(id).is_some())
            .filter(|id| !EXPECTED.iter().any(|(e, _)| e == *id))
            .collect();
        assert!(
            extra.is_empty(),
            "cartas fora da lista do Python: {extra:?}"
        );
    }
}
