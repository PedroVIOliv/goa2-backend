# Rule differences: original Python × reference engine

**v2 · 09/12/2026**: the Rust engine now plays production's rules (version 11); the last column of the summary says what became of each difference, and the rest of the text is the description of the reference as it was on 07/12.

**v1 · 07/12/2026**: first version.

Until 09/12 the Rust engine copied the rules of the **reference engine**, the Python of the
`ludoroo-ai` branch: the **original Python** plus our changes. Since 09/12 (`production-rules`) it
plays the original Python's rules, version 11, and our changes that only help a bot sit behind the
bot-only offer filter (`Game::offer_filter`, off by default, per seat). This document lists those
changes: how the original Python behaves, what we changed, why and in which commit.

**What counts as a difference**

- **Rule:** changes what happens in the game.
- **Menu:** changes the options offered to a player. Examples: not offering an
  attack with no target, nor a "repeat?" when there is nothing to repeat.
- **Do not count:** structural changes, speed gains with an identical result and
  bot-only changes. They are in the [appendix](#appendix-commits-that-are-not-a-rule-difference),
  one line per commit, to show that nothing was left out.

**Versions compared**

- **Original Python:** local ref `upstream/main` = `0f9f937`, a commit of
  01/11/2026. The last fetch of the original repository on this machine was on
  28/11/2026, at 11:12. The ref was not updated for this research, so nothing
  the original Python changed after that is here.
- **Reference engine:** `ludoroo-ai` at `dc95744`, of 07/12/2026, 10:18.
- **Common point:** the merge-base of the two is `0f9f937` itself. Therefore the
  reference contains the whole original Python, plus 247 commits.
  - 40 of those commits touch `src/goa2` (the engine and the server).
  - The others only touch the bot (`src/automata`), the tests, the documentation
    and the dependencies.
- **Size:** the net diff in `src/goa2/engine`, `domain`, `scripts` and
  `data` has 31 files, with 1,072 lines added and 217 removed.
  `src/goa2/data` (the cards) did not change: no card text or number is
  different.
- **Sources:** only the git history and the code on both sides. Each claim
  carries the commit. The context of the decisions comes from
  `docs/ia/bot-goa2-por-dentro.md` of the reference, in the sections
  "Partidas avaliadas com você" and "Decisões do Jonathan".

## Summary

| # | Difference | Type | Has a rules version? | Commits | In the Rust since 09/12 |
|---|---|---|---|---|---|
| 1 | On an initiative tie within a team, only the tied heroes choose who acts | rule | no (stays in the server) | `1e55629` | kept (server) |
| 2 | The charges of Brogan, Garrus and Cutter need an enemy that the action can affect | rule | **yes, v12** | `0d262f7`, `19e59d9` | **removed**; production's adjacency; `RULES_VERSION` is 11 |
| 3 | NebKher laughs without the game asking | rule | no | `e21bb26` | production asks YES/NO; filter on: only YES, forced |
| 4 | An attack or skill with nothing to choose does not appear in the menu | menu | no | `879a7d8` | bot-only filter |
| 5 | A Gydion spell that would do nothing cannot be cast | menu | no | `879a7d8`, `c6ecb50` | bot-only filter (nothing castable: the full list) |
| 6 | The game does not ask "repeat?" when there is nothing to repeat | menu | no | `7995d5f` | production asks; filter on: only NO, forced |
| 7 | A "choose one" mode with no target does not appear | menu | no | `2e5a2da`, `07b9b0e` | bot-only filter |
| 8 | Re-run attack with no target: only the swap for Clear appears | menu | no | `8340c08` | bot-only filter |
| 9 | Fast travel with no safe destination also disappears from the executed-card menu | menu | no | `51cb4b1`, `e43162c`, `8340c08` | bot-only filter (production's check on the turn menu stays) |
| 10 | When respawning a minion in the lane, a redone question asks for the minion again, not the hex | menu | no | `b38f921` | kept |
| 11 | Whoever copies a Gydion card sees the prepared spells ("rule A") | confirmation, the game does not change | no | `d7608ed`, `9e362bc` | kept (not on the wire) |
| 12 | The choice of the mines path accepts the answer as a number | answer format | no | `6b76f3d` | kept |

Items 4 to 9 use the same mechanism: the engine tests the option on a copy of
the game before offering it. This test is called the **rehearsal** here and has
its own section:
[The rehearsal inside](#the-rehearsal-inside-detail-for-rust).

---

## 1. On an initiative tie within a team, only the tied heroes choose

**How it is in the original Python.**

- When heroes tie on initiative, the coin chooses the team, if they are on
  different teams.
- If that team has more than one hero in the tie, the engine asks the team who
  acts first. The options are the tied heroes.
- The question goes to the whole team (`team:RED`), and the server accepts the
  answer from any hero of that team, even one that is not in the tie.
- The bot of a tied hero also waited for the answer of any human on the team.

**How it is in the reference.**

- The options stay the same: the tied heroes.
- Only they can answer. The server refuses, with "not your turn", the answer of
  a teammate who is outside the tie.
- In the bot, only the tied ones count as the ones who answer. Two tied bots
  decide between themselves, even with a human on the team.

**Why.** In the 1st evaluated game (28/11), "no empate do mesmo time decidia
quem não estava empatado" [on a tie within the same team, whoever was not tied decided].
Jonathan's decision, also of 28/11: "No empate do mesmo time, decidem os empatados"
[on a tie within the same team, the tied ones decide].

**With the main frontend.** The `master` frontend shows the choice to the whole
team, and the teammate outside the tie gets an error if they click
(`docs/pesquisa/contrato-frontend.md`). Jonathan's decision on 07/12/2026: the
rule stays, and we accept this screen defect, which does not break the game.

**In the code.**

- The engine step (`ResolveTieBreakerStep`, in `engine/steps/selection.py`)
  did not change.
- The rule lives in the server: `validate_tie_breaker_scope`, in
  `server/errors.py`. It is called in both answer entry points,
  `routes_games.py` and `ws.py`, and uses `tied_hero_ids`, from `domain/input.py`.
- In the bot, the change is in `src/automata/runtime/driver.py`.

**Commits.** `1e55629`.

## 2. Charges: the destination needs an enemy that the action can affect

**The cards**

- **Brogan** (attacks). Mad Dash: "Before the attack: Move 2 spaces in a
  straight line to a space adjacent to an enemy unit, then target that unit.
  (If you cannot make this move, you cannot attack.)". Bullrush does the same
  with 2 or 3 spaces, and Furious Charge with 2, 3 or 4.
- **Garrus** (inside the attack). Blunt Force and Send Flying: "After the attack:
  You may move 1 space [Send Flying: up to 2] to a space adjacent to an enemy
  hero; if you do, push that hero 3 spaces, ignoring obstacles."
- **Cutter** (skills). Brace for Impact, Ramming Speed and Crashland: "Move
  3 [3 or 4; 3, 4 or 5] spaces in a straight line, ignoring obstacles, to a
  space adjacent to an enemy hero; that hero discards a card, if able."

**How it is in the original Python.**

The engine reads "next to an enemy" as a presence check: any enemy unit counts,
immune or not. Examples that count: a protected heavy minion, a hero immune to
attacks and a hero immune to every enemy action.

So the charge can end next to an enemy that the next part of the card (attack,
push, make discard) cannot affect, because an immune unit cannot be targeted.

This reading comes from item 1.4 of the original Python's audit
(`docs/audit_claims_tracker.md`, resolved in `a051b19`, of 21/07/2026). The
audit removed the immune filter from all presence checks, based on this rule in
`deterministic_rules.md`: "Effects that check for unit presence
(i.e. 'if you are adjacent to a minion') will count immune units". According to
the audit, this replaced an earlier reading of Cutter, in which the destination
needed a non-immune enemy.

**How it is in the reference (rules version 12).**

Only a hex next to an enemy that the action itself can affect at that moment
counts as a destination. This depends on the kind of immunity:

| Enemy next to the destination | Brogan (attack) | Garrus (push, inside the attack) | Cutter (skill) |
|---|---|---|---|
| No immunity | works | works | works |
| Protected heavy minion (immune) | does not work | does not apply (only a hero counts) | does not apply (only a hero counts) |
| Hero immune to every enemy action | does not work | does not work | does not work |
| Hero immune only to attacks (Tigerclaw after Blend Into Shadows) | does not work | does not work | **works** |

What happens next:

- The heavy minion works again when it loses its protection. This is in the test
  `test_charge_lands_next_to_the_heavy_once_it_is_unsupported`, from `0d262f7`.
- With no valid destination, Brogan's attack and Cutter's skill do not even
  appear in the menu, because of the rehearsal (item 4).
- Garrus's displacement is optional ("you may"). With no destination, it is
  just skipped, and the attack happens normally.
- **Games created before this change (version lower than 12) follow the old
  rule**, so that replay and rewind keep working.

**Why.**

- In the review of the 8th game (02/12, `a2ba34c5f9d7`), Mad Dash and Bullrush
  ended next to an immune heavy minion or next to Tigerclaw immune to attacks.
- Jonathan's decision of 02/12: "Quem avança até um inimigo para agir sobre ele
  só pode parar ao lado de um inimigo que essa ação alcance, e isso depende da
  imunidade" [whoever advances to an enemy to act on it can only stop next to an
  enemy that this action reaches, and that depends on immunity].
- The reasoning: these cards do not check presence. The hero walks to the enemy
  to act on it ("then target that unit", "push that hero", "that hero
  discards"), so the enemy next to it is part of the target.
- It is the opposite of item 1.4 of the original Python's audit. According to
  the doc, Jonathan has already talked to Pedro about it.

**In the code.**

- The rule is in `charge_anchor_filter`, in `engine/filters_composite.py`:
  - below version 12, it returns the old presence filter
    (`AdjacencyFilter`);
  - from it on, it counts around the hex the enemy units that pass the
    `ImmunityFilter`, the normal target filter. It handles the protected heavy
    minion, immunity to every enemy action and, only when the current action is
    an attack, immunity to attacks.
- Garrus and Cutter use the filter with `heroes_only=True`.
- The filter is used in `scripts/brogan_effects.py`, `garrus_effects.py` and
  `cutter_effects.py`.
- The constant is `CHARGE_ANCHOR_IS_TARGETABLE = 12`, in
  `domain/rules_version.py`.

**Commits.**

- `0d262f7`: Brogan. Creates version 12.
- `19e59d9`: Garrus and Cutter, with the filter common to the three.

## 3. NebKher laughs without the game asking

**The cards**

- Diabolical Laughter: "Laugh diabolically; if you do, choose up to three
  times — • Swap with an Illusion token in radius. • Place an Illusion token in
  an adjacent space. • Swap two resolved cards of an enemy hero in radius,
  without canceling active effects."
- The level 8 passive: "Each time after you laugh diabolically as part of
  performing an action, all enemy heroes in radius discard a card, or are
  defeated."

**How it is in the original Python.**

- The engine asks "Laugh diabolically?" to the hero who plays the card, with the
  options yes and no.
- If they answer no, nothing happens, and the rest of the card ("choose up to
  three times") is skipped.

**How it is in the reference.**

- Whoever plays the card always laughs, with no question.
- The rest does not change: the laughter is recorded, the `HERO_LAUGHED` event
  comes out, and the level 8 passive fires right after, before the rest of the
  card.

**Why.**

- Refusing wastes the card, and laughing costs nothing.
- The live bot refused twice in game `8ea6a1597695`.
- Jonathan's decision of 05/12: "a risada do NebKher fica automática (quem
  escolhe a habilidade ri; o sim/não é só sabor)" [NebKher's laughter becomes
  automatic (whoever chooses the skill laughs; the yes/no is just flavor)].
- The AI doc records: "Vale só neste ramo (servidor de teste e geração); o
  jogo principal ainda pergunta." [It holds only in this branch (test server and
  generation); the main game still asks.]

**Attention.** The change has no rules version.

- `LaughStep` kept the `prompt` field only so that old saves still load.
- From reading the code (I did not test it), a game recorded before, in which
  the laughter question was answered, does not redo identically in the
  reference: the recorded answer would go to the next question.

**In the code.** `LaughStep`, in `engine/steps/effects.py`.

**Commits.** `e21bb26`.

## 4. An attack or skill with nothing to choose does not appear in the menu

**How it is in the original Python.**

- The card menu offers Attack and Skill whenever no rule forbids the action
  (for example, an effect that prevents skills). The engine does not look at
  whether there is a target.
- If the player chooses an attack with no target, the mandatory target choice
  is left with no candidate and the action is aborted. The turn ends with
  nothing happening, and the card was played for nothing.

**How it is in the reference.**

Before offering, the engine rehearses each Attack and Skill option on a copy of
the game:

- **The option disappears** when, up to the first decision, the action aborts for
  lack of a candidate with nothing having happened.
- **The option stays in the menu** if before that any question appears or if
  something happens. Examples of a question: a "before the attack" passive, a
  movement before the attack, the choice of which piece acts, a "choose one".
- Move, fast travel, clear and hold do not go through the rehearsal.

This holds in three places:

- in the menu of the card of one's own turn;
- in the menu of a card executed from another. Example: NebKher's Mind Grip,
  "Perform an action on the card in the previous turn slot of an
  enemy hero". Here, if no option is left, the action stops right there, in the
  real game too;
- in the choice of Gydion's spell (item 5).

**Only the offer changes:** an Attack or Skill answer already recorded is still
accepted, so that old games redo identically.

**Why.**

- The commit says: "The rules do not let a hero take an action whose first
  required choice is empty: an attack with no target, a spell with no target.
  The engine offered them anyway; choosing one ended the turn doing nothing,
  and for Gydion it also spent the spell."
- The change is recorded in the AI doc as "O motor deixou de oferecer ação
  sem efeito em 29/11" [the engine stopped offering actions with no effect on 29/11].
- Why a rehearsal, and not a reading of the cards: "Card texts are too varied
  to read this statically".

**In the code.**

- `engine/probe.py`, a new file, with the function `choice_does_something`.
- `ResolveCardStep` and `PerformCardActionStep`, in `engine/steps/cards.py`.

**Commits.** `879a7d8`.

## 5. A Gydion spell that would do nothing cannot be cast

The school-of-magic cards say, for example: "Choose and cast one spell in
the spellbook — • 'Find Familiar' • 'Dimension Door' • 'Cloud Kill'".

**How it is in the original Python.**

- The school card lists all the prepared spells it allows.
- The chosen spell leaves the book (is spent) before its action is done. An
  attack spell with no target is spent with no effect.
- With no allowed prepared spell (Gydion's first round), the school card's
  skill appears and casts nothing.

**How it is in the reference.**

- The list only brings the spells that, rehearsed, do something besides holding
  or clearing. An attack spell with no target does not appear, nor does a spell
  whose menu would only offer hold and clear.
- If no spell is left, the action stops. That is why the rehearsal of the card
  menu hides the school skill in this case.
- With no allowed prepared spell, the school skill does not appear in the menu.
  A Skill answer already recorded still resolves, casting nothing (`c6ecb50`).
- Only the offer changes: with a pending answer, any eligible spell is
  accepted.

**Why.**

- With `879a7d8`, the spell is no longer spent for nothing.
- The adjustment of `c6ecb50` came from an audit of 10 recorded games, with
  1,622 card choices. In that audit, the cards played with the action badly
  evaluated dropped from 120 to 12.

**In the code.** `CastSpellStep` and `_spell_does_more`, in
`engine/steps/spells.py`.

**Commits.** `879a7d8`, `c6ecb50`.

## 6. The game does not ask "repeat?" when there is nothing to repeat

Example, Xargatha's Cleave: "Target a unit adjacent to you. After the
attack: May repeat once on a different enemy hero."

**How it is in the original Python.**

- Whenever no rule prevents the repetition, the engine asks "Repeat
  action?", with yes and no.
- This happens even when the repetition has no target. If the player says yes,
  the repetition aborts with no effect.

**How it is in the reference.**

- The engine rehearses the "yes". If the repetition would have nothing to
  choose, the step ends without asking, the same as refusing.
- Mandatory repetitions, which do not ask, did not change.

**Why.** Cleave asked "repeat?" after the minion fell, but the only other hero
next to it was Tigerclaw, immune to attacks through Blend into Shadows. The AI
doc records: "O defeito vinha de antes do nosso trabalho." [The defect predated our work.]

**Attention.** The change removes a question and has no rules version (see the
[points that need a decision](#points-that-need-a-decision)).

**In the code.** `MayRepeatNTimesStep`, in `engine/steps/utility.py`.

**Commits.** `7995d5f`.

## 7. A "choose one" mode with no target does not appear

These are the "Choose one — • … • …" cards, which the engine treats as a number
choice with labels. Examples: Wuk's Tree Slam and Trample, Swift's Reload!,
Throwing Axe, Trinkets's Rapid Redeployment.

**How it is in the original Python.**

- All the modes allowed by the filters are offered.
- A mode with no target, when chosen, ends the action with nothing.

**How it is in the reference.**

- **In the real game**, when there are 2 or more modes, each mode is rehearsed.
  The rehearsal includes the steps that were already stacked after the choice,
  because that is where the modes live.
- The modes that would stop for lack of a target before anything happens are
  removed.
- If no mode works, all are offered, as before.
- **During the rehearsal of the card menu**, a "choose one" with no useful mode
  aborts. That way the attack or skill itself does not appear in the menu
  (`07b9b0e`).
- Only the offer changes: an answer is still checked against all the modes.

**Why.**

- In the 6th game (01/12, `4d817e4bae3c`), Tree Slam, Reload! and Trample always
  fell on the last option, which did nothing.
- In the 7th game (01/12, `e964b471ba5d`), Tree Slam with no mode with a target
  wasted 4 turns: R3T2, R4T1, R5T2 and R6T1.

**In the code.** `SelectStep`, in `engine/steps/selection.py` (the
`TargetType.NUMBER` branch with `number_labels`). The `floor=0` parameter comes
from `engine/probe.py`.

**Commits.** `2e5a2da`, `07b9b0e`. Commit `b5394b0` only gains speed:
inside a rehearsal, the engine stops at the first useful mode.

## 8. Re-run attack with no target: only the swap for Clear appears

Example, Swift's Reload!: "Choose one — • Perform the primary action of
your rightmost resolved card. • Defeat a minion adjacent to you."

**How it is in the original Python.**

- Since rules version 1 (`dd6f7a8`, from the original Python itself),
  re-running the primary action of Movement or Attack offers the swap, as in a
  normal turn: Movement can become Fast travel, and Attack can become Clear.
- The menu shows "Primary: ATTACK" and "Replacement: CLEAR", even when the
  copied attack has no target. Choosing ATTACK, in that case, does nothing.

**How it is in the reference.**

- If the rehearsal shows that the attack has no target, only the swap for Clear
  is offered.
- With no possible swap (version 0, Clear forbidden or nothing to clear), there
  is no menu, and the attack is done directly, as before.
- An ATTACK answer already recorded is still accepted.

**Why.** In the 9th game (02/12, `463973bfcabd`), Swift repeated Snipe (R2T2)
and Prepared Shot (R3T2) with no target and lost the turn.

**In the code.** `PerformPrimaryActionStep`, in `engine/steps/cards.py`.

**Commits.** `8340c08`.

## 9. Fast travel with no safe destination also disappears from the executed-card menu

**How it is in the original Python.**

- The menu of the card of one's own turn already hid fast travel when there is
  no safe zone to go to (`_fast_travel_has_safe_zone`).
- The menu of a card executed from another, which includes the cast spell, did
  not do this check. It offered fast travel even with no safe destination, and
  choosing it ended the turn without moving the hero.

**How it is in the reference.**

- The same check as the turn card's menu now holds here too.
- Only the offer changes: an answer already recorded stays accepted (`e43162c`).
  The first version, `51cb4b1`, also tightened the checking of answers and
  broke the rewind of game `a2ba34c5f9d7`.
- In this same menu, a refused answer makes the engine ask again for the
  already-filtered menu. Before, it asked for the complete list (`8340c08`).

**Why.** In the 8th game (02/12, `a2ba34c5f9d7`), Gydion's Expeditious Retreat
ended a turn without moving the hero.

**In the code.** `PerformCardActionStep.is_action_available`, in
`engine/steps/cards.py`.

**Commits.** `51cb4b1` (only the engine part), `e43162c`, `8340c08`.

## 10. When respawning a minion in the lane, a redone question asks for the minion again

Some cards respawn a minion on a hex of the lane, like Gydion's Create Undead
and Dodger's Necromancy/Necromastery. The engine asks in two stages: first the
hex, then the type of minion, when more than one works.

**How it is in the original Python.**

- It can happen that the step is resolved again after the hex was chosen, but
  before the player chooses the minion. This happens in a rollback or when the
  bot's search puts the pending question back on a copy.
- In that case, the engine goes back to offering the hexes.
- From reading the code: since the chosen hex is still stored, a new hex answer
  is not accepted, and the engine asks for the hex again.
- In the bot's search, this brought the game down (`RootMismatchError`, in
  Gydion's respawn, seed 69 of g0).

**How it is in the reference.**

- The engine asks again for the minion, if more than one still works.
- If none does, it forgets the hex and goes back to the choice of hexes.
- In a straight game, with no redone question, nothing changes.

**In the code.** `RespawnMinionAtHexStep._resolve_lane_bound`, in
`engine/steps/combat.py`.

**Commits.** `b38f921`.

## 11. Whoever copies a Gydion card sees the prepared spells ("rule A")

**How it is in the original Python.**

- The game view hides from the other players which spells Gydion prepared. It
  shows only how many there are.
- But when another hero copies a Gydion card that casts or removes prepared
  spells, the choice request lists the spells to that hero, by id and by name.
  An example is NebKher copying Find Familiar ("remove up to three other
  prepared spells").

**How it is in the reference.**

- The game is the same: whoever copies sees the spells and chooses. It is
  "option A", decided by Jonathan on 06/12.
- The only change is a mark on the options, `metadata.revealed_to_chooser = true`,
  which says that this revelation is intentional.
- The bot's encoder only accepts a hidden card when it comes with this mark.
  Any other hidden card is still barred.

**Why.**

- Without the mark, the bot's encoder refused the hidden card, on purpose, so as
  not to leak information.
- That is why 37 of the first ~6,650 games of h3 were skipped.
- Jonathan decided that whoever copies sees the spells, instead of choosing
  blind.

**For Rust.** Show the spells to whoever copies and put the mark.

**In the code.** `_revealed_spell_options`, in `engine/steps/spells.py`, used
by `CastSpellStep` and by `RemovePreparedSpellsStep`.

**Commits.**

- `d7608ed`: the copied Find Familiar.
- `9e362bc`: casting a copied spell.

## 12. The choice of the mines path accepts the answer as a number

This is not a rule difference: the options and the result are the same. But it
is a difference in what the engine accepts as an answer, and Rust needs to know.

**How it is in the original Python.**

- In the choice of the path through Min's mines, the options have ids "0", "1",
  and so on.
- The engine compares the answer with this text. An answer with the integer 0
  is not recognized, and the question repeats.
- The bots answer with the integer, because `selection_value()` converts numeric
  ids into integers. In the search, the question repeated 256 times and the game
  aborted.

**How it is in the reference.** The engine converts the answer to text before
comparing. For a client that already sends text, nothing changes.

**In the code.** `MinePathChoiceStep`, in `engine/steps/movement.py`.

**Commits.** `6b76f3d`.

---

## The rehearsal inside (detail for Rust)

Items 4 to 9 depend on the rehearsal (`choice_does_something`, in
`engine/probe.py`, created in `879a7d8`). It approximates the rule "an action
whose first mandatory choice is empty cannot be taken". For the rules parity
check, Rust needs to reproduce it in the same edge cases.

**What the rehearsal does**

1. Copies the game state. The board hexes are shared, and only the occupancy is
   copied.
2. On the copy, answers the question under test with the option tested.
3. Runs the steps that this answer stacks. With `floor=0`, it also runs the ones
   already stacked below; this is used in the "choose one".
4. Decides as follows:
   - **"does nothing"** (the option leaves): the action aborted because of a
     mandatory choice with no candidate, before any question and with no event;
   - **"does something"**: a question appeared. In the spell, the question only
     counts if it has an option besides hold and clear;
   - **"does something"**: a following step generated an event;
   - **"does something"**: the stack returned to the starting point without
     aborting;
   - **"does something"**: 500 steps passed with no decision.

Two execution details:

- The events of the step under test itself do not count (for example, the
  "spell cast" event of `CastSpellStep`). Only the events of the following steps
  count.
- Steps whose condition is false are skipped.

**Depth.** A rehearsal can contain others. For example, the menu tests the
attack, the attack reaches a "choose one", and the "choose one" tests its modes.
Each place only rehearses up to a depth, where 0 is the real game:

| Where | Step in the code | Rehearses up to depth | If no option is left |
|---|---|---|---|
| Menu of the turn's card | `ResolveCardStep` | 0 | the other actions (move, hold etc.) remain |
| Re-run attack with swap for Clear | `PerformPrimaryActionStep` | 0 | only Clear |
| Menu of an executed card or of a cast spell | `PerformCardActionStep` | 2 | the action aborts |
| Choice of the spell | `CastSpellStep` | 1 | the action aborts |
| School with no allowed prepared spell | `CastSpellStep` | only inside a rehearsal (1 or more) | aborts in the rehearsal; in the real game it ends without casting |
| "Repeat?" | `MayRepeatNTimesStep` | 1 | does not ask and does not repeat |
| "Choose one" with 2 or more modes | `SelectStep` (number with labels) | 2 | in the real game, offers all; inside a rehearsal, aborts |

- Filtering only happens when there is no pending answer ("only the offer
  changes"). The exceptions are the "repeat?", which stops asking, and the cases
  that abort.
- Inside a rehearsal, the "choose one" stops at the first useful mode, because
  the outer rehearsal only needs to know whether there is one (`b5394b0`, speed
  only).

## Rules versions

"Old games keep the old rule" is a mechanism of the original Python,
created in `dd6f7a8` (28/09/2026). The reference only added one version.

**Where it lives**

- **The constants:** `src/goa2/domain/rules_version.py` has one integer
  constant per rule change and `CURRENT_RULES_VERSION`, which is the highest.
- **In the state:** `GameState.rules_version`, in `domain/state.py`, is 0 by
  default. It is saved with the state, and saves from before the mechanism
  load as 0.
- **At creation:** `GameSetup.create_game(..., rules_version=CURRENT_RULES_VERSION)`,
  in `engine/setup.py`.
- **In the replay:** the replay log header records `rules_version`
  (`record_setup`, in `server/replay.py`). The creation points pass
  `state.rules_version` to it (`routes_games.py` and `routes_draft.py`). When
  rebuilding, `build_session_from_setup` reads `setup.get("rules_version", 0)`.
  That is why a log without the key rebuilds at version 0.
- **In the rules:** each rule tests `state.rules_version >= X` for the new
  behavior, or `< X` for the old one.

**How a game chooses its version.** When created, the game receives the current
version of the code and keeps it for its whole life. Replay and rewind rebuild
the game with the recorded version. The reason is in the file header:

> "Rewinds and replays rebuild a game by re-running its recorded decisions, so
> a rule change that alters which decisions the engine asks for must be gated
> on this version; otherwise games started before the change can no longer
> rebuild."

**The existing versions**

| Version | Constant | What changes | Origin | Commit |
|---|---|---|---|---|
| 1 | `REPERFORM_OFFERS_REPLACEMENT` | when re-running a primary action, it can swap for Fast travel or Clear | Original Python | `dd6f7a8` |
| 2 | `ATTACK_IMMUNITY_COVERS_WHOLE_ACTION` | immunity to attacks covers every effect of the attack | Original Python | `c2274a6` |
| 3 | `HURRY_UP_INITIATIVE_OVERRIDE` | Hurry Up! changes initiative only while the card has not been resolved | Original Python | `9e2c980` |
| 4 | `TARGET_DEFEAT_LOG` | "if the target is (or is not) defeated" reads the defeat record | Original Python | `038bcb5` |
| 5 | `EMPTY_MEANS_NOT_OBSTACLE` | a hex that is an obstacle for the actor is not an empty hex | Original Python | `038bcb5` |
| 6 | `TOKENS_CANNOT_CROSS_MINES` | a moved token (Pyro) does not cross mines | Original Python | `038bcb5` |
| 7 | `THIS_TURN_OUTLASTS_END_OF_TURN` | "this turn" effects hold during the end-of-turn triggers | Original Python | `949ee11` |
| 8 | `SIGILS_BIRD_SINGLE_TARGET_PROMPT` | the Rune Sigils bird offers units and minions together | Original Python | `86c4faf` |
| 9 | `ROLLING_STONE_SKIPS_DENIED_SPACES` | Rolling Stone skips the hexes that count as an obstacle | Original Python | `86c4faf` |
| 10 | `SHARED_ACTION_LIFECYCLE` | forced movements and repetitions are complete actions | Original Python | `d9a21f3` |
| 11 | `TOKENS_BLOCK_HERO_RESPAWN` | a token on the respawn point blocks the hero | Original Python | `0f9f937` |
| 12 | `CHARGE_ANCHOR_IS_TARGETABLE` | the charge destination needs an enemy that the action can affect (item 2) | **reference** (gone from the Rust since 09/12) | `0d262f7` |

**What the reference versioned and what it did not.**

- Only the change to the charges got a version.
- The menu changes of items 4, 5, 7, 8 and 9 were made so as not to need a
  version: only the offer changes, and the recorded answers remain accepted.
  This was fixed on purpose in `e43162c`, after `51cb4b1` broke a rewind.
- The changes that **remove a question** were left without a version:
  - the laughter (`e21bb26`);
  - the "repeat?" (`7995d5f`);
  - the abort of the executed-card menu when no option is left
    (`879a7d8`);
  - the abort of the spell choice when none can be cast (`879a7d8`).

**Attention for the parity check.** Whoever builds a `GameState` directly starts
at version 0, that is, at the oldest rules. The scenario builder of Python's
effect tests (`tests/engine/effects/builders.py`) does this. The tests that
exercise a new rule set the version by hand.

## Points that need a decision

1. **Answers that were not offered are still accepted.** In items 4, 5, 7,
   8 and 9, the reference filters only the offer, and the engine still accepts
   the hidden option. The server does not check whether the answer was among the
   options. Should Rust accept it too (exact parity check and old replays) or
   refuse (cleaner)?
2. **Questions removed without a version.** There are four: the laughter, the
   "repeat?", the abort of the executed-card menu and the abort of the spell
   choice. A game recorded before that went through one of these questions does
   not redo identically (code reading, not tested). Will Rust need to redo games
   recorded in Python? If so, these changes need a version.
3. **Number of version 12.** The reference uses 12 for its rule. If the original
   Python creates its own version 12, the two will collide on the next merge. It
   is worth agreeing the numbering with the original Python (for example,
   reserving a range for the reference) before Rust records games.
4. **The rehearsal is an approximation.** "Nothing to choose" becomes "aborts
   before any question and with no event", with depths 0, 1 and 2 and a limit of
   500 steps. In edge cases the implementation holds, not the rulebook.
   Example: an earlier question that changes nothing keeps the action in the
   menu. For the parity check, Rust needs to copy exactly this behavior.
   Confirm that this is what we want.
5. **Where the rule that supports the rehearsal comes from.** The sentence "an
   action whose first mandatory choice is empty cannot be taken" is in commit
   `879a7d8`, and Mad Dash's text reinforces it ("If you cannot make this move,
   you cannot attack"). But it is not in the original Python's
   `deterministic_rules.md`. Confirm the source.
6. **The laughter only exists in the reference.** The AI doc says the main game
   still asks. In the case of the charges, there is a record of a conversation
   with Pedro. In the case of the laughter, there is not. Take it to the
   original Python?
7. **The initiative tie stays in the server, not in the engine.** If Rust
   replaces only the engine, the check stays in the Python server. If it also
   replaces the server, it has to go along.
8. **The original Python's ref is from 28/11.** What the original Python did
   after that is not compared here. The comparison needs to be redone at each
   update.

## Appendix: commits that are not a rule difference

Below are the commits of the range that touch `src/goa2` and change neither rule
nor menu, or that, besides a part already described above, have a bot-only part.
The other 207 commits of the range only touch `src/automata` (the bot), `tests`,
`docs`, `pyproject.toml`, `uv.lock` and `.gitignore`.

- `dc95744` (07/12): bot. Rung 2 is now played by the hybrid; only `server/bot_factory.py` changes.
- `b5394b0` (05/12): rule of thumb (fixes from the 05/12 sweep) and speed in the engine. In the rehearsal, the "choose one" stops at the first useful mode, and tokens are shallow-copied. The games are identical (same bench summary).
- `a8b733a` (04/12): speed. The simulations get 14% faster, with an identical result: range filters first, barriers only with a barrier effect, shallow copies.
- `e818e8e` (03/12): speed. Shallow card copy.
- `c6ecb50` (03/12): bot (quick card score). The engine part is in item 5.
- `de92ef8` (03/12): bot. The quick score asks the engine's menu (`exact_cards`); only `bot_factory.py` changes.
- `51cb4b1` (02/12): bot (immune heavy minion, hybrid charge). The engine part is in item 9.
- `fc8cfa5` (02/12): server. `GOA2_HYBRID_VALUE_MODEL` variable for the bots.
- `0735ec7` (29/11): bots. Compact value model, optional.
- `4495966` (29/11): bots. Battle zone and live-bot hints.
- `acf32c2` (28/11): bots. The rule-of-thumb choice is kept absent contrary evidence.
- `6e3a275` (28/11): bots. Search across several processes.
- `2619430` (28/11): speed. Work that does not depend on the candidate runs once per selection.
- `37945ca` (28/11): speed. The search copies share the hexes, and a single validator serves all the states.
- `3e1ed60` (28/11): speed. Hex arithmetic does not go through pydantic validation; the hash and the order are the same.
- `5d7d5e5` (28/11): speed. Fast travel and topology in the bot's simulations.
- `314948e` (28/11): merge of the original Python (`0f9f937`) into the reference; brings nothing of its own.
- `8729dc9` (28/09, ludoroo): landing of the Gen1 stack. Bot hooks in the engine (stop before a step, session without undo copies) and bot server.
- `22cef92` (28/09, ludoroo): search limits and bot replays. A bot's automatic answer freezes the undo, like the clock's.
- `ddc46d2` (28/09, Lucas): merge of the original Python of the time; no effect on the net diff.
- `22f4b23` (28/09, ludoroo): syncs fixes from the original Python (minion return, effect timing); in the net diff, equal to the original Python.
- `b511ba8` (28/09, ludoroo): bot. Prior sampling.
- `851f96a` (25/09, ludoroo): adapters of the learned model. `GameState.game_type` is now kept, and only the bot and the training read it.
- `f44027e` (25/09, ludoroo): bot. Learned runtime and search.
- `7e75671` (25/09, ludoroo): classic bot runtime.
  - Creates `domain/card_knowledge.py` and the `public_revealed_cards` record (the cards everyone has already seen, for the bot to draw the hidden hands). The calls in the engine only record and decide nothing.
  - Puts the bots in the server and keeps `bot_specs` in the save.
