# Inventory of the reference engine's functions

Ticket: `.scratch/motor-rust/issues/01-inventario-do-motor-de-referencia.md`.

**Source:** only the reference engine's code, worktree `/var/www/html/goa2/goa2-backend.wt/ludoroo-ai`, commit `dc95744` (07/12/2026). Every path below is relative to that root; `file:line` points to the passage. The repository's docs (`docs/CODEBASE_MAP.md` and the like) were used only as a hint and checked against the code; `CODEBASE_MAP.md` is out of date (it says "steps.py, ~3700 linhas, 50+ classes", `docs/CODEBASE_MAP.md:241`; today there are 137 classes in 11 files).

**How I measured:** `grep`, `wc -l` and an AST read of the 34 effect files. No test was run. Sizes in **physical lines** (with comments and docstrings), not `cloc` lines.

**Legend of "used by":** **M** = the engine itself; **E** = effect files; **S** = live server (`src/goa2/server`); **B** = bot (`src/automata`); **F** = command-line tools and scripts; **T** = tests.

**Legend of the proposals** (in lay terms):
- **stays the same**: the same behavior and the same name or format seen from outside. Anyone who knows Python recognizes it at once.
- **changes shape**: the same behavior, done another way inside (usually to be fast).
- **ceases to exist**: Rust does not need it; the justification says why.

## Summary

1. The engine is a **step-stack interpreter**. Each card, when resolved, becomes a list of steps; the `process_stack` loop (`src/goa2/engine/handler.py:48`) takes the step on top, executes it, pushes the new steps it generates and stops when a step asks a player for a decision. The decision comes back through `submit_input` (`handler.py:26`), which writes the answer into the step itself, and the step is executed again from the start, now with the answer.
2. There are **137 concrete step types** in 11 files (13,370 lines). The `StepType` enum has 139 values: 1 is the generic base, 2 are dead (`CREATE_MODIFIER`, `DRAW_CARD`, no class) and 1 is an alias (`may_repeat_once` points to `MayRepeatNTimesStep`, `src/goa2/engine/step_types.py:122`). The effects use ~100 of them; 32 are used only by the engine.
3. **53 filters** in 5 files (2,895 lines) pick candidates for the selections; validation (`ValidationService`, 1,158 lines) answers "can X do Y to Z?".
4. **580 card effects + 22 spells** (Gydion) in 34 `*_effects.py` files (27,678 lines), for **32 game heroes + Cordelia (in playtest) + 2 test ones** (Knight, Rogue). An effect is a Python class registered by a decorator; almost all only build a list of steps and filters (82% do not read the state when building).
5. The heroes' data (604 cards plus the 22 spells) is in Python code (10,948 lines); the 6 maps are in JSON.
6. The **engine's only random draw is at game creation** (tie-break coin and order of the mines), with Python's generator (`random.Random`). Recorded game = seed + list of decisions (replay); rebuilding requires the same draw.
7. There is **rules versioning**: 12 versions, ~25 points in the code that choose the old or the new rule depending on the game's version (`src/goa2/domain/rules_version.py`).
8. The state is copied through **at least 7 different paths** (deep copy with shared board, JSON for "undo", `pickle` between processes, copy of steps when building them...).
9. The server uses a narrow API (`GameSetup.create_game`, `GameSession`, `build_view`, persistence, replay). The **bot goes deep**: it copies the state, looks at the type of the step on top of the stack, calls loose rules and filters and **reads the cards' recipe** (the steps and filters an effect builds) to score moves.
10. The engine **rehearses choices on a copy of the game** to build the menu (`src/goa2/engine/probe.py`): an attack, skill, "choose one" mode or spell whose first mandatory step has no candidate is not offered. This is an engine rule, not just the bot's, and depends on a rehearsal depth kept outside the state.

## Tables by area

### 1. Rules and phases

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| Phases: planning → reveal → resolution → cleanup → level up → end (`GamePhase`, 7 values) | `src/goa2/engine/phases.py`; `src/goa2/domain/models/enums.py:104` | 533 lines | M; S and B via `GameSession`; B calls `commit_card`/`uncommit_card` directly in determinization (`src/automata/runtime/determinize.py:22`); T | stays the same (rule); changes shape (code) | It is pure rule. The functions (`commit_card` `phases.py:29`, `pass_turn` :99, `uncommit_card` :126, `finish_planning` :171, `start_revelation_phase` :222, `start_resolution_phase` :273, `resolve_next_action` :372, `end_turn` :471, `start_end_phase` :527) become Rust functions with the same name. |
| Loose rule functions: movement range, valid path, immunity, valid target, fast travel, path with mines, illusion | `src/goa2/engine/rules.py` | 657 lines | M, E; B (`heuristic_agent.py:36`, `search/public_consequence.py:13`) | stays the same | The bot calls them directly (`find_reachable_hexes`, `validate_target`, `is_immune_to_actor`, `get_safe_zones_for_fast_travel`, `can_perform_action_on_card`); they must remain exposed to the bot in Rust. |
| Computed values (attack, defense, range... with items, auras and effects) | `src/goa2/engine/stats.py` | 492 lines | M; E (every effect receives `CardStats`, `src/goa2/engine/effects.py:153`); B (`get_computed_stat`, `compute_card_stats`) | stays the same | Rule; the bot depends on it. |
| Active effects on the board (29 types, 4 durations) and their cycle: create, activate, expire, cancel | `src/goa2/engine/effect_manager.py`; `src/goa2/domain/models/effect.py` | 430 + 320 lines | M, E, B | stays the same (rule); changes shape (data) | `ActiveEffect` is a flat record with ~45 optional fields (`effect.py:184`), each type using a few. In Rust it can become one record per type; the behavior stays. |
| Topology: distance, neighborhood and straight line, respecting effects that split the map | `src/goa2/engine/topology.py`; `src/goa2/domain/hex.py`; `src/goa2/domain/board.py` | 564 + 281 + 152 lines | M, E (filters); B (`get_topology_service`) | stays the same; changes shape | The board is fixed after creation (`session.py:190`); neighborhoods can be precomputed tables. |
| Lane logic: wave push, zones, enemy count | `src/goa2/engine/map_logic.py` | 207 lines | M; B (`zones_between`) | stays the same | Rule. |
| Heroes with several pieces (Razzle) | `src/goa2/engine/hero_pieces.py`; `src/goa2/engine/steps/pieces.py` | 45 + 555 lines | M, E | stays the same | Rule. |
| Game creation: map, counters, tokens, starting minions, coin | `src/goa2/engine/setup.py` (`create_game` :81) | 365 lines | S (`routes_games.py:105`, `routes_draft.py`), B (`harness/game_runner.py`), F, T | stays the same (rule); see random draw in area 11 | It must produce the same initial state for the same seed, or replays cannot be redone. |
| Starting positions (choose a hex or swap with an ally before the game) | `src/goa2/engine/starting_positions.py` | 193 lines | S (`ws.py:510`), replay (`replay.py:770`); B **does not use** | stays the same | Pre-game rule; the request id comes from `uuid4` (`starting_positions.py:159`) and becomes a counter (area "Facts"). |
| Consensus interventions ("overrides": 19 operations, from moving a piece to aborting an action) | `src/goa2/engine/overrides.py` | 820 lines | S (`routes_overrides.py`, `ws.py:718`), replay (`replay.py:821`) | stays the same, if the server starts using Rust | Table tool, not rule. The bot does not use it. |
| Game clock (time bank) | `src/goa2/domain/time_control.py`; `src/goa2/server/time_control.py` | 451 + 844 lines | S; the engine only carries it in the state (`state.py:87`) and gives it back intact on "undo" (`session.py:165`) | changes shape | No rule reads the clock (only `setup.py` creates it). In Rust it leaves the engine's state and stays with the server. |

### 2. Step stack

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| Interpreter: `process_stack` (with `stop_before_step`), `submit_input`, `push_steps`, cleanup after an abort, switching who answers (Hanu's control) | `src/goa2/engine/handler.py` | 248 lines | M; S and B via `GameSession`; T (1,383 calls to `process_stack` and 778 to `push_steps` in `tests/engine`) | changes shape | The loop stays the same (stack, skip by key, abort, ask for a decision, limit of 1,000 steps `handler.py:55`). Inside, a `match` over a closed list of steps instead of Python objects. |
| Step base: `GameStep` (type, id, pending answer, mandatory, `active_if_key`/`skip_if_key`) and `StepResult` (finished, asks for decision, new steps, abort, events) | `src/goa2/engine/steps/base.py` | 136 lines | M, E | changes shape | Same fields and same contract. The automatic deep copy of nested steps (`base.py:67`, `isolate_steps` :118) **ceases to exist**: in Rust a step template is an immutable value and the copy is explicit. |
| Registration and serialization of steps and filters (union by type, patching fields at import time) | `src/goa2/engine/step_types.py` | 221 lines | M (persistence, "undo") | ceases to exist | It exists because Pydantic does not see the subclasses by itself (`step_types.py:158`). In Rust, the closed list of steps already knows how to write and read itself (serde). |
| The 137 steps, by family (table below) | `src/goa2/engine/steps/*.py` | 13,370 lines | M, E (~100 of them), B (reads a few, see area 10) | stays the same (name and fields); changes shape (code) | The map demands an almost mechanical translation of a new card, "with the same blocks and step names". |
| Execution context: free dictionary between steps, with a stack of contexts for nested actions | `state.execution_context` (`src/goa2/domain/state.py:111`); `push_action_context`/`restore_action_context` (`steps/phases.py:38`, :56) | — | M, E; S writes `rollback_frozen` (`server/bots.py:393`, `server/time_control.py:427`); B writes its own marks (`harness/game_runner.py:378`) | changes shape | Values of any type under ~580 key names chosen in the effects (area "Facts"). In Rust, keys become internal numbers and values a closed type (id, hex, number, yes/no, list). |

**Step families** (the file name is the family; names without the `Step` suffix):

| Family | File | Lines | No. | Steps |
|---|---|---|---|---|
| Cards, coins and items | `steps/cards.py` | 2,681 | 27 | SetCardInitiative, RestoreCardInitiative, DiscardCard, ResolvePreActionDiscard, ForceDiscard, ForceDiscardByColor, ForceDiscardOrDefeat, ResolveCardText, ResolveCard, SwapCard, SwapWithDeckCard, SwapItemCard, SwapResolvedCards, RetrieveCard, RetrieveUnresolvedCard, CountCards, GainCoins, LoseCoins, RevealHandCard, CheckSoloWin, GainItem, StealCoins, PerformPrimaryAction, PerformCardAction, ConvertCardToItem, ResolveUpgrades, RoundReset |
| Combat, defeat and respawn | `steps/combat.py` | 2,318 | 17 | SnapshotAdjacentHeroes, AttackSequence, ResolveCombat, CheckTargetDefeated, RemoveUnit, DefeatUnit, CheckMinionProtection, RespawnHero, RespawnMinion, RespawnMinionAtHex, CheckLanePush, LanePush, MinionBattle, ReturnMinionToZone, SpendAdditionalLifeCounter, RestoreSpentLifeCounter, TriggerGameOver |
| Movement and displacement | `steps/movement.py` | 1,982 | 17 | MoveUnit, MoveSequence, FastTravel, FastTravelUnit, FastTravelSequence, MinePathChoice, TriggerMine, ResolvePreActionMovement, ResolveTurnStartHex, PlaceUnit, SwapUnits, MoveTowardTarget, PushUnit, CoDirectionalDrag, DirectionalMoveUnits, ResolveDisplacement, ForceDefenseCardMovement |
| Tokens, turrets, markers and runes | `steps/markers.py` | 1,136 | 12 | RemoveToken, PlaceToken, PlaceTokenBatch, PlaceTokensInLine, PlaceTokenTrail, OfferRockUltimate, PlaceTurret, RemoveTurret, MoveToken, PlaceMarker, RemoveMarker, PlaceRunes |
| Selection and questions to the player | `steps/selection.py` | 1,258 | 9 | Select, MultiSelect, ChooseMinionRemoval, AskConfirmation, ResolveTieBreaker, GuessCardColor, ChooseCardColor, ChooseRune, RevealAndResolveGuess |
| Active effects and passives | `steps/effects.py` | 863 | 9 | CreateEffect, ScheduleJourneyReturn, ScheduleActionControl, FinishedExpiringEffect, CancelEffects, CheckPassiveAbilities, OfferPassive, Laugh, MarkPassiveUsed |
| Turn flow | `steps/phases.py` | 422 | 7 | FindNextActor, FinalizeHeroTurn, EndPhaseCleanup, EndPhase, AdvanceTurn, RestoreActionType, RestoreActionContext |
| Multiple pieces | `steps/pieces.py` | 555 | 5 | ChooseActingPiece, SetActingPiece, SpawnHeroPiece, RazzleMirroredPush, RemoveHeroPiece |
| Reactions and defense | `steps/reactions.py` | 440 | 4 | ReactionWindow, ResolveDefenseText, ResolveOnBlockEffect, ConfirmResolution |
| Spells (Gydion) | `steps/spells.py` | 328 | 4 | CastSpell, WishSequence, PrepareSpellbook, RemovePreparedSpells |
| Logic, counting and repetition | `steps/utility.py` | 1,087 | 26 | LogMessage, FlipTieBreakerCoin, SetContextFlag, AddContextValue, SetActor, RecordTarget, RecordHex, CheckZoneChange, CheckDistance, ComputeDistance, MayRepeatNTimes, MayRepeatOnce, ValidateRepeat, CheckAdjacency, CountAdjacentEnemies, CheckUnitType, CombineBooleanContext, Count, CollectUnits, CheckContextCondition, CheckHeroDefeatedThisRound, CheckUnitFilters, CheckUnitOnBoard, ComputeHex, ForEach, ApplyAfterAttackCardText |

The 32 steps that **no effect cites** (only the engine pushes them): AdvanceTurn, AskConfirmation, CancelEffects, CheckMinionProtection, ChooseActingPiece, ChooseMinionRemoval, ConfirmResolution, FastTravel, FastTravelUnit, FindNextActor, FinishedExpiringEffect, LanePush, LogMessage, MarkPassiveUsed, MinePathChoice, OfferPassive, ResolveCardText, ResolveDisplacement, ResolveOnBlockEffect, ResolvePreActionMovement, ResolveTieBreaker, ResolveUpgrades, RespawnHero, RespawnMinion, RestoreActionContext, RestoreActionType, RestoreCardInitiative, RetrieveUnresolvedCard, ReturnMinionToZone, RoundReset, TriggerGameOver, TriggerMine.

The most used by the effects (build calls, AST read): Select 540, AttackSequence 169, CheckContextCondition 155, SetContextFlag 99, MoveUnit 90, CreateEffect 60, SwapUnits 39, RetrieveCard 38, ForceDiscard 34, MayRepeatOnce 28.

### 3. Filters and validation

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| 53 filters (`FilterType`, `enums.py:262`), each with `apply(candidate, state, context)` and `bind` to evaluate many candidates at once (`filters_base.py:33`, :40) | `src/goa2/engine/filters_*.py` | 2,895 lines | M (selections, attacks, counts, auras); E (the most used: Range 451, Team 260, UnitType 224, Obstacle 134); B (applies `target_filters` directly, `heuristic_agent.py:472`) | stays the same (name and semantics); changes shape | Building blocks of the cards; the name has to be the same for the translation to be mechanical. Inside, a closed list like the steps. |
| By file | hexes (`filters_hex.py`, 14: Obstacle, HexBatchCompletable, TokenRemovalCompletable, Terrain, AdjacentToTerrain, AdjacentToObstacles, Range, SpawnPoint, AdjacentSpawnPoint, BattleZone, SpawnPointTeam, HasEmptyNeighbor, MovementPath, FastTravelDestination); units (`filters_units.py`, 18: Team, UnitType, ContextIds, HeroPiece, CanRepeat, TokenType, MinionTypes, Adjacency, Immunity, UnitOnSpawnPoint, AdjacencyToContext, ExcludeIdentity, HasTurnStartPosition, RemainedInPlace, CanBePlacedByActor, CanBeMovedByActor, HasMarker, AdjacentToToken); geometry (`filters_geometry.py`, 13: LineBehindTarget, NotInStraightLine, InStraightLine, StraightLinePath, HasStraightLineDestination, FarthestEmptyAdjacent, SameDirectionFromOrigin, MaxEmptySpacesInLine, SpaceBehindEmpty, RelativeDistance, ClearLineOfSight, CoMoverValidHex, BetweenHexes); cards (`filters_cards.py`, 5); composite (`filters_composite.py`, 3: Or, And, CountMatch) | 869 / 584 / 843 / 153 / 163 lines | — | — | — |
| Recovering and saving filters (revalidate, `dump_filters`, extra fields kept for old saves) | `src/goa2/engine/filters_base.py:47`–:96 | ~50 lines | M (persistence) | ceases to exist | Works around Pydantic's import order (`filters_base.py:83`). In Rust the saving is derived from the type. |
| `ValidationService`: move, be moved, pushed, swapped, placed, targeted, act, repeat, travel; obstacle for the actor; passable token; terrain hex | `src/goa2/engine/validation*.py` (6 parts joined by inheritance, `validation.py:14`) | 1,158 lines | M (filters and steps via `state.validator`, `state.py:301`); E | stays the same (function); changes shape | The most called: `is_obstacle_for_actor` 25, `is_passable_token` 13. In Rust, loose functions over the state, with no object kept in a global cache (`state.py:32`). |

### 4. Card effects

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| Effect API (`CardEffect`): steps of the primary action, of the defense, of the "if blocked"; passives (trigger, uses per turn, optional, when to offer, steps); value and movement auras; action prohibition; "play two cards" | `src/goa2/engine/effects.py:128`–:400 | 526 lines | M (when resolving a card: `steps/cards.py:682`, :1909, :2237); B (`heuristic_agent.py:1499` builds the steps to read them) | changes shape | The engine always calls the public version (`get_steps`), which computes the values and stamps the source card on the effects created (`bind_effect_cards`, `effects.py:78`). That stays; the shape of the effect in Rust is ticket 07. |
| Registry: decorators `@register_effect("id")` and `@register_spell_effect("id")`, two namespaces (card and spell), refusal of a repeated id | `effects.py:403`–:470 | ~70 lines | M | changes shape | In Python the registration happens as a side effect of importing the file, by two different loaders (`src/goa2/bootstrap.py:9` and `src/automata/runtime/effects.py:16`). In Rust, a fixed table built at compile time: there is no "I forgot to import". The ids (strings) stay the same, because they are in the cards' data and in the saves. |
| The 580 effects + 22 spells, by hero (table below) | `src/goa2/scripts/*_effects.py` (34 files, 679 classes) | 27,678 lines | M, B | changes shape (almost mechanical translation) | See "how an effect is written" below. |
| Hero functions used outside the hero's file | `dodger_effects._actor_has_tide_of_darkness` used by the engine (`filters_hex.py:562`, :603, :633); `snorri_effects.active_runes` and `ursafar_effects.is_enraged` used by the bot | — | M, B | changes shape | A dependency from the engine into a hero file. In Rust, these queries go to the common rules module. |
| Ultimates resolved in the engine itself by id | `over_the_top` (Brynn, `filters_hex.py:381`), `one_man_army` (`steps/cards.py:2670`), `wish` (`steps/spells.py:110`, :175); `chaos_incarnate` (Ignatia) and `rock_and_a_hard_place` (Mrak) have no registered effect | — | M | stays the same | Explains why Brynn, Ignatia and Mrak have 17 effects and not 18. It is rule; it goes along. |

**How an effect is written.** A class inherits from `CardEffect`, gets `@register_effect("id")` and returns, in `build_steps(state, hero, card, stats)`, a list of steps with filters inside. Example: `noble_blade` (`src/goa2/scripts/arien_effects.py:81`) is a `SelectStep` of the target with `RangeFilter(max_range=1)` and `TeamFilter("ENEMY")`, an optional `SelectStep` of a neighboring unit, a `SelectStep` of a hex with `active_if_key`, a `MoveUnitStep` and the attack. The decisions between steps go through context keys (`output_key="victim_id"`, then `target_key="victim_id"`). Measurements from the AST read:
- 454 build methods (`build_steps` 409, `build_defense_steps` 21, `get_passive_steps` 17, `build_on_block_steps` 7); only 83 (18%) use `state` and 102 (22%) have an `if`. **The rest is a fixed recipe from the hero, the card and the computed values.**
- They use 96 step types and 50 of the 53 different filters. No effect file defines its own step or filter: all the blocks are in the engine.
- 374 registered classes inherit directly from `CardEffect`; the others share code between tiers (`_ChargeAttackEffect` 6, `_SwapEffect` 5 and several bases with 3).
- Passives and auras are data (`PassiveConfig`, `StatAura`, `MovementAura`, `effects.py:17`–:63), not steps.

**Effects per hero** (`@register_effect` registrations, spells apart; file lines):

| Hero | Effects | Lines | Hero | Effects | Lines | Hero | Effects | Lines |
|---|---|---|---|---|---|---|---|---|
| Arien | 18 | 738 | Hanu | 18 | 612 | Silverarrow | 18 | 740 |
| Bain | 18 | 835 | Ignatia | 17 | 949 | Snorri | 18 | 904 |
| Brogan | 18 | 900 | Min | 18 | 924 | Swift | 18 | 693 |
| Brynn | 17 | 703 | Misa | 18 | 723 | Takahide | 20 | 726 |
| Cordelia | 18 | 771 | Mortimer | 18 | 1,091 | Tali | 18 | 717 |
| Cutter | 18 | 744 | Mrak | 17 | 524 | Tigerclaw | 18 | 1,111 |
| Dodger | 18 | 954 | NebKher | 18 | 884 | Trinkets | 18 | 722 |
| Emmitt | 18 | 828 | Razzle | 18 | 614 | Ursafar | 18 | 1,182 |
| Garrus | 18 | 665 | Rogue (test) | 3 | 108 | Wasp | 18 | 898 |
| Gydion | 2 + 22 spells | 883 | Rowenna | 18 | 1,073 | Whisper | 18 | 1,418 |
| | | | Sabina | 18 | 841 | Widget | 18 | 667 |
| | | | | | | Wuk | 18 | 805 |
| | | | | | | Xargatha | 18 | 731 |

Knight (test) has no effects file.

### 5. Hero and map data

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| Hero definition: cards (id, name, tier, color, initiative, primary action and value, secondary actions, range, radius, item, `effect_id`, text), ultimate, spells | `src/goa2/data/heroes/*.py`: 35 hero files + `__init__.py` + `registry.py` (the "38" of the ticket also counts the `__pycache__` folder) | 10,948 lines; 604 `Card(...)` (32 heroes × 18, Takahide 20, Knight 3, Rogue 5) + 22 `SpellCard.define` (Gydion) | M (creation), S (hero list, `routes_heroes.py`), B (`HeroRegistry`, network vocabulary), T | changes shape | It is data, not rule. Pedro keeps writing heroes in Python, so the source and the path to Rust are an open question (export to a neutral file or translate). The card ids stay the same. |
| Hero registry: difficulty stars, "playtest" mark (Cordelia, `cordelia.py:317`), refusal of a repeated card id between heroes | `src/goa2/data/heroes/registry.py` | 141 lines | S, B | stays the same | `HeroRegistry.get` returns a deep copy on every call (`registry.py:107`); in Rust, a query to immutable data. |
| Test heroes Knight and Rogue | `knight.py`, `rogue.py`, `rogue_effects.py` | 64 + 97 + 108 lines | T; the bot's loader imports every hero (`src/automata/runtime/effects.py:25`) and `gen1_arena` counts "test fixtures included" (`src/automata/scripts/gen1_arena.py:140`); the server does not list them (`src/goa2/data/heroes/__init__.py` does not import them) | open question | Do they stay in the network's vocabulary? |
| Maps | `src/goa2/data/maps/*.json` (6: across_the_river, forgotten_island, magma_and_ice, narrow_passages, vexing_cliffs, vexing_cliffs_v2) + source CSVs | 20–38 KB each | M via `load_map` (`src/goa2/engine/map_loader.py:92`, completes edges and holes), S (`map_paths.py`), B (`DEFAULT_MAP` = forgotten_island, `harness/game_runner.py:38`) | stays the same | Rust reads the same JSON. The edge completion (`map_loader.py:19`) is a reading rule and goes along. |

### 6. Persistence and sessions

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| `GameSession`: `commit_card`, `pass_turn`, `uncommit_card`, `finish_planning`, `advance` (with `stop_before_step`), `rollback`; returns `SessionResult` (type, decision request, phase, winner, events) | `src/goa2/engine/session.py` | 437 lines | S (routes and WebSocket); B (`runtime/driver.py`, `search/ismcts/engine.py`, `harness/game_runner.py`); replay | stays the same (API); changes shape | It is the engine's main door. Keeping the same names makes it easier to swap the engine in the server and in the bot. |
| "Undo" (rollback): snapshot of the state in JSON at each request to the turn's owner, without the board; rules for when the snapshot is valid (another player's decision, hidden reveal, timeout freeze it) | `session.py:141`–:306 | ~170 lines | S (undo button); replay (`rollback` record); B turns the snapshot off (`create_rollback_snapshots=False`) | stays the same (rule of when it is allowed); changes shape (the snapshot) | The JSON snapshot (`model_dump`, `session.py:192`) becomes an in-memory copy of the state, cheap in Rust. The segment rules stay, because they change what the player can do. |
| Saving and loading a server game: atomic JSON with the **entire state, including the step stack**, players' tokens, undo snapshot, replay log, bots | `src/goa2/engine/persistence.py` | 181 lines | S (`registry.py` saves after every change) | changes shape | The format is Pydantic's, with Python class names. Whether Rust will read Python saves is an open question. |
| Migrations of old saves (single lane, degraded filters, `InputResponse.from_legacy`, `cheat_gold`, `_resolve_legacy` in combat) | `state.py:337`, `board.py:67`, `input.py:335`, `replay.py:815`, `steps/combat.py:1406` | — | M, S | ceases to exist (if Rust does not read old saves) | They serve to load files from old Python versions. |
| Rewiring references after loading: deck cards shared with hand and discard, tokens shared between supply and registry, hex occupancy | `state.py:412` (`unify_token_references`), :434 (`unify_card_references`), :491 (`rebuild_occupancy_cache`) | ~110 lines | M | ceases to exist | In Python the same card is one object in several lists and the JSON loses that. In Rust each thing exists once and the lists keep its number. |
| Server game registry, unloading of idle games, separate process for heavy work | `src/goa2/server/registry.py`, `workers.py`, `bounded_compute.py` | 473 + 121 + 384 lines | S | stays in the server | Not engine. The separate process exists to escape Python's GIL (`workers.py:1`–:11); with a Rust engine it can shrink. |

### 7. Replays

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| Replay log (JSONL): header with map, heroes, type, seed, coin, rules version and engine commit; one line per decision (commit, uncommit, pass, input, rollback, override, timeout, starting position) plus clock telemetry | `src/goa2/server/replay.py:1`–:62 (format), `ReplayRecorder` :168 | 868 lines | S (all games), B (`gen1_arena.py:105` writes; `human_match_rate.py:45` reads) | stays the same (format) | Decisions are independent of the engine: it is the natural path to compare Python and Rust and to carry games from one to the other. |
| Redoing a game: `build_session_from_setup` (:428), `replay_game` (:478), `_apply_decision` (:753), going back in time (`ov_rewind` redoes from the seed, :507), cursor with cache (`ReplayCursor` :699), check at the end of the game (`verify_replay` :519) | `replay.py`; `routes_replays.py`; `share_bake.py` | — | S (viewer, sharing, rewind consensus), F (`src/goa2/scripts/replay.py`), B | stays the same | Depends on the engine being deterministic from the seed (area 11) and respecting the rules version (area 12). Cost today: ~18 ms per decision on the server (`share_bake.py:3`). |

### 8. Per-player views and hidden information

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| `build_view(state, for_hero_id)`: state seen by one player, with others' face-down cards hidden, generic mines, guess and card reveal, clock | `src/goa2/domain/views.py:25` | 694 lines | S (`ws.py:218`, `STATE_UPDATE` message); B (`observation/projector.py:10`, the snapshot that becomes network input) | stays the same (format); changes shape | The format is the contract with the frontend and with the network translation. Who builds it (Rust, or Python from the exported state) depends on how the server will use Rust. `reveal_all` exists only for the replay debugger (`views.py:46`). |
| Spectator filter: decision request per player, events without private metadata, mines with no type | `src/goa2/server/visibility.py` (`input_request_for_viewer` :32, `events_for_viewer` :216) | 269 lines | S | stays the same | Contract with the frontend. |
| Hidden inside the state: face-down card (`is_facedown` and the masked `current_*`, `card.py:106`), face-down mine (`setup.py:245`), cards revealed forever (`public_revealed_cards`, `state.py:125`), guess and reveal (`card_guess`, `card_reveal`), option marked `revealed_to_chooser` | `domain/models/card.py`, `state.py`, selection steps | — | M, S, B | stays the same | The engine keeps everything (sees everything); the view is what hides. It is a rule that effects read only the visible face. |
| Public knowledge of each hero's cards (starting cards, revealed, deck hypotheses) | `src/goa2/domain/card_knowledge.py` | 281 lines | B (`heuristic_agent.py:22`; `runtime/determinize.py:13`, which draws the others' hidden cards) | stays the same | Hot part of the bot (the search draws the hidden in each simulation). |

### 9. Events for the frontend

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| `GameEvent` (type, author, target, from, to, metadata) and 38 types (movement, combat, effects, economy, cards, spells, turn, mines, laughter, coin, runes) | `src/goa2/domain/events.py` | 88 lines | S (animation via WebSocket, per-game log `game_logger.py`); B (`_play_out` adds up what happened); **M: the rehearsal uses "did any event come out?" as the signal that the choice did something** (`probe.py:101`) | stays the same | Contract with the frontend and part of the menu rule: the same events have to come out, in the same order, at least up to the first decision. |
| Emission points | 68 constructions of `GameEvent(`: 66 in the steps and in `effect_manager`, 2 in `takahide_effects.py` | — | M | stays the same | Almost every event is born in a step, which helps the translation. |
| Events collected even from aborted steps (`handler.py:77`) and returned in the `SessionResult` | `handler.py`, `session.py:30` | — | S, B | stays the same | Observable behavior. |

### 10. Card rehearsal (probe) and friends

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| `choice_does_something(state, step, selection, worth_asking, floor)`: answers the choice on a copy and runs to the next decision; false only if the action aborts before any decision and with no event; cap of 500 steps (`probe.py:108`) | `src/goa2/engine/probe.py:59` | 114 lines | **M**: the card's action menu (`steps/cards.py:833`), re-running a card's primary action (`PerformPrimaryActionStep`, :1887), executing another card's action (`PerformCardActionStep`, :2141), "choose one" modes (`steps/selection.py:419`), spells (`steps/spells.py:82`), "may repeat" (`MayRepeatNTimesStep`, `steps/utility.py:415`) | stays the same (rule); changes shape | Decides what the player sees in the menu, so it is part of the reference engine's rules (bot diary: "o motor deixou de oferecer ação sem efeito em 29/11" [the engine stopped offering actions with no effect on 29/11], `docs/ia/bot-goa2-por-dentro.md:881`). In Rust the copy becomes cheap. |
| Rehearsal depth (`probing()`) kept in a Python context variable, outside the state (`probe.py:28`) | `probe.py:45` | — | M | changes shape | The limits (`probing() <= 0`, `<= 1`, `<= 2` depending on the step) change the menu inside nested rehearsals. In Rust it becomes a parameter passed along. Copying these limits exactly is an open question. |
| The rule of thumb's "friends", all over a state copy: menu the engine would offer for a card (`_engine_offered_actions` :1445, runs `ResolveCardStep` on a copy), skill that changes nothing (`_skill_changes_nothing` :1828), playing the action through to the end (`_play_out` :1892), rehearsing defense with text (`_rehearse_defense` :1975), rehearsing an upgrade by playing the next round (`_upgrade_trial` :2085) | `src/automata/agents/heuristic_agent.py` | 2,275 lines (the whole file) | B (live bot, generation, search) | changes shape (goes along with the hot part of the bot) | They use `clone_state` from `probe.py`, `step.model_copy(deep=True).resolve(...)` and the reading of the card's recipe: `AttackSequenceStep.target_filters`, `SelectStep.filters`, `RangeFilter` limit (`heuristic_agent.py:1480`–:1700). If in Rust the card stops being a readable list of steps, the bot needs another way to know "what is the range and the target of this attack". |

### 11. Draft, statistics, random draw and seeds

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| Draft (lobby, teams, captains, modes: ban and pick in sequence, simple, chaos) | `src/goa2/draft/*` + `server/routes_draft.py`, `draft_ws.py`, `draft_registry.py` | 551 + 604 lines | S; B **does not use** | stays in the server | It is lobby, not game rule: it ends in `GameSetup.create_game` (`routes_draft.py:115`). Draws with no seed (`routes_draft.py:301`, :347). Under the rule "every choice is strategy", one day the bot may want to draft; that does not require the draft in the engine. |
| Game statistics: text and JSON log per game (`GameLogger`) and result record | `server/game_logger.py`, `server/result_logging.py` | 299 + 25 lines | S | stays in the server | Consumes `SessionResult` and events. (The cards' computed values, also called "stats", are in area 1.) |
| Engine draw: tie-break coin `random.Random(seed).choice([RED, BLUE])` (`setup.py:187`) and order of the mines `random.Random(f"goa2:mine-supply:{seed}").shuffle(...)` (`setup.py:236`) | `src/goa2/engine/setup.py` | — | M | changes shape (same result) | It is the rules' only draw. For Rust to give the same game with the same seed, it has to repeat Python's generator (Mersenne Twister, seeded by integer and by text) and the `shuffle` and `choice` algorithm, or the draw starts being recorded. Open question. |
| Seed: with no seed, it comes from the SHA-256 of the parameters (`setup.py:155`); the server uses `int(uuid4().hex, 16)`, **a 128-bit integer** (`routes_games.py:102`); the bot's generation passes its own (`game_runner.py:209`) | `setup.py`, `routes_games.py`, `routes_draft.py`, `harness/game_runner.py` | — | S, B | stays the same | Rust needs to accept a 128-bit seed. |
| Draws outside the engine: automatic choice at the end of the time (`SystemRandom`, `server/time_control.py:495`, recorded in the replay as a decision); bot: search `random.Random(cfg.seed)` (`search/ismcts/engine.py:2262`), determinization, SHA-256 streams per team in generation (`training/native_generation.py:394`) | — | — | S, B | stays in the server (time); changes shape (bot) | The replay records the result of the time draw, so it does not need to be repeated. The bot's is the bot's. |

### 12. Rules version

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| `rules_version` in the game (`state.py:78`, default 0 for old saves), `CURRENT_RULES_VERSION = 12` | `src/goa2/domain/rules_version.py` | 23 lines | M, E, S (writes it in the replay and the draft), replay | stays the same, up to the version we decide to support | A game keeps the rule it was born with; redoing an old replay requires the old rule (`rules_version.py:1`–:5). |
| The 12 gates and where they are (count of comparisons): 1 re-running the primary offers a swap (`cards.py`); 2 immunity covers the whole attack (3: `rules.py`, `filters_units.py`, `effect_manager.py`); 3 Hurry Up (`cards.py`); 4 "if the target is defeated" reads the defeat log (4: Hanu, Tali, Ursafar); 5 an empty hex is not an obstacle (Dodger); 6 a token does not cross a mine (`validation_terrain.py`); 7 "this turn" holds at the end of the turn (`phases.py`); 8 runes bird (Snorri); 9 Rolling Stone (`filters_geometry.py`); 10 shared action cycle (9: `movement.py`, `utility.py`, Bain, Min, Silverarrow, Tigerclaw, Razzle); 11 a token blocks respawn (`combat.py`); 12 the charge anchor is targetable (`filters_composite.py`, fork rule of 02/12) | 20 files | ~25 gates | M, E | open question | The bot and generation only play the current version. Only the server (games in progress and old replays) needs the old ones. |

### 13. Entry points used by the server and by the bot

| Who | What it imports from the engine | Proposal in Rust |
|---|---|---|
| Server | `GameSetup.create_game`; `GameSession` and `SessionResult`; `InputRequest`, `InputResponse`, `SKIP`, `selection_value`; `build_view` and `_build_board_view`; `planning_open_for_second_card`, `hero_can_play_two_cards`; `save_game`, `load_game`, `load_game_payload`, `delete_game_save`; `OVERRIDE_OPS`, `apply_override_decision`, `get_op`, `summarize_op`; `starting_positions.apply_position` and relatives; `HeroRegistry`, `get_hero_difficulty_stars`; `register_all_effects`; `CURRENT_RULES_VERSION`; types (`GameState`, `GameEvent`, `Hex`, `HeroID`...). It reaches in from outside to `execution_context["rollback_frozen"]` and to `session._rollback_snapshot` (private; `server/bots.py:393`, `server/time_control.py:427`, `server/registry.py:239`) and uses the bot's `clone_state` (`server/bots.py:526`). | stays the same in the names; the two "from outside" accesses become explicit functions (`freeze_rollback`, undo snapshot for saving). |
| Bot | The same as above plus: `clone_state` (two identical copies: `automata/runtime/clone.py:28` and `engine/probe.py:30`); `commit_card`/`uncommit_card` directly; `GameSession(..., create_rollback_snapshots=False)` with `stop_before_step`; type of the step on top (`state.execution_stack[-1].type`, `search/ismcts/engine.py:1360`, :1594) and `step.should_skip`; `ResolveCardStep`, `AttackSequenceStep`, `SelectStep`, `MultiSelectStep`, `PerformPrimaryActionStep`, `SetContextFlagStep`, `push_action_context`; `CardEffectRegistry.get_for_card`; `RangeFilter`, `FastTravelDestinationFilter`, `is_attack_immune_to_actor`; `rules.*`, `stats.*` (including the private `_is_effect_active`), `topology`, `map_logic.zones_between`, `initiative_is_reversed`; `card_knowledge`; `build_view`; `server.replay` and `server.bot_factory` in scripts. | changes shape: the hot bot goes to Rust together with the engine (project map), so these entries become internal calls. The list above is what the Rust engine needs to offer the bot. |

### 14. Tools and tests

| Function | Files | Size | Used by | Proposal in Rust | Justification |
|---|---|---|---|---|---|
| Command line: play in the terminal, redo a replay, check card items, demonstration, migrate shares | `src/goa2/scripts/playtest.py`, `replay.py`, `check_card_items.py`, `demo_step_engine.py`, `migrate_shares.py` | 1,324 + 73 + 75 + 66 + 66 lines | F (people) | redo only `replay` (and maybe `playtest`) | Debugging tools; the others depend on Python or on the server. |
| Speed and equality check: same games, same seeds, fingerprint of the final state | `runs/scripts/engine_parity.py`, `runs/scripts/py_version_bench.py` | — | F | changes shape | Seed of the rules parity check (ticket 08). Asks for `PYTHONHASHSEED=0` (see "Facts"). |
| Tests | `tests/engine` 259 files (82.7 thousand lines), `tests/automata` 116 (42.7 thousand), `tests/server` 40 (12.2 thousand), `tests/domain` 19 (4.3 thousand), `tests/draft` 4 | 143 thousand lines | T | changes shape | The engine tests build the state by hand and push steps (`process_stack` 1,383×, `push_steps` 778×, `.resolve(state` 148×): they test Python from the inside and do not run against Rust. The effect-case runner (`tests/engine/effects/runner.py`: runs the card, expects such a request, chooses such an option) is a format that can be shared. |

## Facts for the Rust design

### State copies (7 paths)

1. **Deep copy with shared board** (`copy.deepcopy(state, {id(board): board})` + a new hex dictionary): `src/automata/runtime/clone.py:28` and an **identical duplicate** in `src/goa2/engine/probe.py:30`. Used by the search (`search/ismcts/engine.py:2028`), determinization (`runtime/determinize.py:33`), the server's bots (`server/bots.py:526`), the engine's and the rule of thumb's rehearsals (5 places in `heuristic_agent.py`). Cost noted: 1.4 ms after the optimizations (`docs/ia/bot-goa2-por-dentro.md:658`); the naive deep copy cost ~3.9 ms (`clone.py:3`). It is only safe because the hexes are swapped by copy when the occupancy changes, never changed in place (`state.py:509`).
2. **Copy of one step** `step.model_copy(deep=True)` to rehearse (`probe.py:77`, `heuristic_agent.py:1842`).
3. **JSON snapshot** of "undo" (`model_dump` + `model_validate`, `session.py:183`–:210) and of saving (`persistence.py:58`, :110).
4. **`pickle`** of the state for the parallel-search processes (`search/ismcts/root_parallel.py:72`, :141) and for the server's heavy-work process (~90 ms round trip, `server/workers.py:10`).
5. **Copy of nested steps at construction** of every step (`base.py:67`, `isolate_steps` :118) and in the expansion of repetition templates (`steps/utility.py:397`, :1005).
6. **Per-hero copy when creating the game** (`HeroRegistry.get`, `registry.py:107`).
7. **Partial copies with `model_copy(update=...)`** in steps and effects (`steps/effects.py:149`–:169, `steps/markers.py:590`, `steps/combat.py:234`, `steps/movement.py:232`, `effect_manager.py:106`).

Python tricks to make the copy cheaper, which **cease to exist** in Rust: `Hex.__deepcopy__` returns the object itself (`hex.py:75`); `Card.__deepcopy__` is a shallow copy (`card.py:96`). In Rust, copying the state is copying contiguous memory, without walking objects.

### Pydantic dependency

- Every step, filter, card, unit, effect and `GameState` itself are Pydantic models: **every step created during the game goes through validation** (and through the copy of nested ones). Assignment is not validated (only `SpellCard` has `validate_assignment`, `spell.py:31`), so mutation is a direct write.
- Saving depends on unions built at import time and on patches to the fields (`step_types.py:158`), with protection for whoever forgets to give a type to a new step (`base.py:48`).
- 39 validators and serializers in the engine and the domain (`@model_validator`, `@field_validator`, `@field_serializer`), most of them to read old saves and to redo shared references.
- In Rust: types checked at compile time, derived saving (serde), no validation at play time. Input validation stays only at the border (player's answer, loaded file).

### Mutation patterns

- Steps change the state directly (`hero.gold += ...`, lists with `append`/`pop`) and change **themselves**: the step keeps the pending answer, counters and marks (`base.py:68`–:75). The step is at the same time a recipe and a state machine.
- **The same card is the same object** in the deck, in the hand, in the played pile and in the discard; the same token is in the supply and in the entity registry (`state.py:412`, :434). In Rust: each card exists once and the lists keep its number.
- Hex occupancy is a cache derived from positions (`state.py:491`); the hexes are swapped by copy so that the search copies share the rest (`state.py:509`).
- The execution context is a free dictionary: 63 literal keys in the engine and the effects, ~580 distinct names passed through `*_key=` parameters in the effects, 23 `*_KEY` constants. Values of any type.
- The effects build the steps **at the moment the card resolves**, with the state and the values of the moment (`steps/cards.py:682`); 18% of the build methods read the state.

### How a decision is asked for and resumed

1. `process_stack` takes the step on top; if `active_if_key`/`skip_if_key` say to skip, it skips (`handler.py:71`).
2. The step returns `StepResult`. With `requires_input`, the interpreter **puts the step back on the stack**, fixes the request id in the step (`pending_request_id`), switches who answers if there is Hanu's control (`handler.py:212`) and stops, returning the `InputRequest` (type among 22 values, options with id, can skip, can undo, context; `input.py:48`, :154).
3. `submit_input` checks the request id (with `InputResponse`) and writes `{"selection": ...}` into the step (`handler.py:26`).
4. On the next `advance`, the step runs **again from the start**, recomputes the options and checks the answer; an invalid answer makes it ask again, it is not an error (`input.py:30`). That is why each decision computes the options twice. The offer may be narrower than what is accepted ("only the offer narrows", `steps/selection.py:422`), so that old replays remain valid.
5. `abort_action` discards the rest of the action up to a boundary step (`ConfirmResolution`, `FinalizeHeroTurn`, pending combat, another hero's nested action; `handler.py:106`–:209).
6. The legal moves the bot sees are the request's options (`runtime/driver.py:390`).

Consequence for Rust: no coroutine or pause in the middle of a function is needed. The same scheme works: step with state, stack, and "run again with the answer".

### Determinism

- **Random ids**: `step_id = str(id(object()))` (memory address, `base.py:40`); request id `uuid4` (`input.py:165`, `starting_positions.py:159`). The bot's generation rewrites everything after each move to stay stable (`harness/game_runner.py:191`). In Rust: counters, and this fix **ceases to exist**.
- **Set order**: the equality checks and the generations run with `PYTHONHASHSEED=0` (`runs/scripts/engine_parity.py:8`, `runs/scripts/py_version_bench.py:7`, `night_*.sh` scripts), a sign that the iteration order of `set` may leak into results. I found iterations over `set` in the engine that seem not to affect rules (`phases.py:331`, `effect_manager.py:284`, `steps/effects.py:512`, `steps/combat.py:1263`); the real leak may be in the bot. Not located.
- **Global state** outside the `GameState`: registries of effects and heroes (filled at import), rehearsal depth (`probe.py:28`), cached `ValidationService` (`state.py:32`), single topology service (`topology.py:470`), rule-of-thumb caches (`heuristic_agent.py:1442`, :1475). In Rust: fixed data or parameters.
- Safety limits: 1,000 steps per `process_stack` (`handler.py:55`), 500 steps per rehearsal (`probe.py:108`).
- 354 log calls (`logger.info/debug/warning`) in the engine and the effects, several on the hot path. In Rust, logging that can be turned off at no cost.

### Costs noted in the code (not measured by me)

| What | Value | Source |
|---|---|---|
| Ordinary game change on the server | ~17 ms of engine | `server/workers.py:10` |
| Sending the state to another process and back | ~90 ms | `server/workers.py:10` |
| Redoing a replay | ~18 ms per decision | `server/share_bake.py:3` |
| Writing a ~210 KB save | ~1.8 ms (before ~10 ms) | `engine/persistence.py:72` |
| Copying the state for the search | 1.4 ms (03/12) | `docs/ia/bot-goa2-por-dentro.md:658` |
| Rehearsing a card in the real decision | ~15 ms per card | `docs/ia/bot-goa2-por-dentro.md:711` |

## Open questions

1. **Python's saves.** Does Rust need to open a Python server save (JSON with the step stack inside, Python class names)? Simpler alternative: at switch time, redo each game in progress from the replay (seed + decisions), which is independent of the engine. I recommend the second; then the old-save migrations cease to exist.
2. **Old rules versions.** Implement the 12 gates (to redo old replays and finish games started before a change) or only the current version, accepting that old-version replays only open in Python? The bot and generation only use the current one.
3. **Draw at creation.** For "same seed, same game" between Python and Rust, Rust has to copy Python's generator (Mersenne Twister, integer seed of up to 128 bits and text seed for the mines, `choice` and `shuffle`). Another way out: the replay header starts recording the coin (it already does) and the order of the mines. The first changes nothing in Python; the second changes the replay format.
4. **Where the hero data comes from in Rust.** Pedro keeps writing heroes in Python. Export the cards to a neutral file (JSON) read by both, or translate by hand like the effects?
5. **Shape of the effect and the bot that reads cards.** The rule of thumb reads the cards' recipe (attack filters, range of the first selection). If in Rust the effect becomes compiled code, the bot needs another source for this information. It goes to ticket 07, but weighs on the choice.
6. **Rehearsal depth.** The limits `probing() <= 0/1/2` and the cap of 500 steps change the menu inside nested rehearsals. Copy to the letter (easy parity check) or define a cleaner rule (becomes a rule difference to document)?
7. **Set order.** Where exactly does the order of `set` (dependent on `PYTHONHASHSEED`) change results? Without that, the rules parity check may report a false difference. It needs its own investigation, probably with a fix in Python (sorting).
8. **The server and Rust.** If the server stays in Python calling Rust through a bridge, views, spectator filter, events, overrides, starting positions, clock, persistence and replay may stay in Python reading the exported state. If the server also goes to Rust, all of this comes in. The answer decides half of the "stays the same" lines above.
9. **Knight, Rogue and Cordelia.** Do the test heroes come into Rust? The network's vocabulary counts the 35 ("the 32 of the game, playtest Cordelia, test fixtures Knight and Rogue", `src/automata/models/shared_encoder/schema/vocabulary_v3.py:10`), but the current generation uses only the 32 (`docs/ia/bot-goa2-por-dentro.md:362`). Does Rust need only the ids (for the vocabulary) or the whole heroes?
10. **Draft and starting positions outside the bot.** The bot does not choose a starting position nor draft. Under the rule "every choice is strategy", does this enter the Rust engine's scope (exposing it as a decision) or is it left for later?
