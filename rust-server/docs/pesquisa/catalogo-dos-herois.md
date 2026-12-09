# Catalog of the heroes to port

**Version 2 · 07/12/2026** · Cordelia (beta, `is_playtest=True`) leaves the plan until she is officially released (Jonathan's decision): batch 2 becomes Sabina and Wasp. The tables below still count her.

**Version 1 · 07/12/2026** · first version: AST sweep of the 34 `*_effects.py` files of the reference (`dc95744`), new pieces per hero, shared pieces, special mechanics and a proposal of batches. Generated with `tools/conferencia/catalogar_herois.py`.

## Summary

- **To port:** 31 heroes with a real game (30 of the playable pool + Cordelia, who is playtest) and 2 test heroes (Rogue and Knight, outside the batches). Arien and Brogan are already complete. The remaining 32 effect files (31 heroes + Rogue; Knight has no file) add up to **566 effects**: from the 602 registered (580 card effects and 22 Gydion spells) the 36 of Arien and Brogan come out.
- **New pieces:** 69 steps and 33 filters that Rust does not have and some hero uses; **24 steps and 17 filters are used by 2 or more heroes**. Arien and Brogan exercise 20 steps and 15 filters.
- **What repeats the most** (pool heroes that use it): utility steps (`CountStep`, `ForEachStep`: 12 each), generic filters (`CardsInContainerFilter`: 11, `CountMatchFilter`: 10), tokens on the board (`PlaceTokenStep`: 10; 11 heroes in all), the `should_offer_passive` hook (10), end-of-turn effect (`DELAYED_TRIGGER` or `finishing_steps`: 9), nested action `PerformPrimaryActionStep` (6).
- **Tokens:** 15 types, each used by a single hero, but all the token infrastructure (place, remove, move, clear at the end of the round, spawn on top) serves 11 heroes. It is the largest shared piece.
- **Active effect types:** of the 29, five are checked (by a game or by `tests/active.rs`), three have a query written and never exercised, sixteen stop with `not ported` where they are queried and five have no query at all in Rust (see section 4.4).
- **Those that touch the whole engine:** NebKher (topology, illusions, card of the previous slot), Gydion (spellbook), Razzle (several pieces: `create_game` refuses), and to a lesser degree Emmitt (two cards, reversed initiative), Hanu (action control) and Snorri (runes).
- **Proposal:** 13 batches (section 6) and a foundation in 3 stages. The foundation fits in 3 stages: stage 1 frees batches 1, 2 and 13 (Razzle); stage 2, batches 3, 4 and 12 (Gydion); stage 3, the rest. The three big heroes (Razzle, Gydion, NebKher) are staggered by what each one asks for.
- **Recorded games:** 31 heroes × 2 seeds (LONG, `forgotten_island`, against Brogan), 4.0 MB compressed. No hero failed in recording. Razzle records, but Rust does not create the game: her fixture stayed in `tests/fixtures/traces-pendentes/` (section 8).

## 1. How it was done

- **Sweep:** `tools/conferencia/catalogar_herois.py` (only `python3`, without the reference's venv) reads the 34 `*_effects.py` with `ast`. For each registered effect (`@register_effect`, `@register_spell_effect`) it follows the class inheritance of the file and the module's helper functions and classes, and collects: `*Step`, `*Filter`, enum members (`EffectType`, `TokenType`, `MarkerType`, `RuneType`, `PassiveTrigger`, ...), arguments of each step and filter, functions imported from `goa2.engine.*`.
- **Body of the steps:** for each step and filter the sweep also records the enum members cited in the class body (e.g. `ScheduleActionControlStep` creates `CONTROL_NEXT_ACTION` without Hanu's script citing it). This goes in as 'indirect'.
- **Hooks, passives, auras and 'two cards':** from `data/effects.json` (what each class overrides), cards and ultimates from `data/heroes.json`.
- **'Already exists in Rust':** the variants of `steps::Step` and `filters::Filter` (read from `src/steps.rs` and `src/filters.rs`) and the reading of the `not_ported!` points in `src/`. Existing does not mean checked: 'checked' is what Arien and Brogan exercise in the 18 recorded games. A step that exists may not accept a new argument; the list of unexercised arguments is in `--hero`.
- **Limits:** the sweep reads names. What a step does inside (other steps it stacks, `EffectManager`, `rules.py`) only shows up when the body cites an enum. Piece counts are therefore a floor. Sizes are **physical lines of Python**, not Rust effort.
- **For a single hero:** `python3 tools/conferencia/catalogar_herois.py --ref $REF --hero Mortimer` prints his sheet (missing pieces, with whom each one is shared, file and Python lines, steps and filters of each card).

## 2. What Rust already has

- **Steps checked by a game** (Arien and Brogan use them in the effects): `AttackSequence`, `CheckAdjacency`, `CheckContextCondition`, `CheckHeroDefeatedThisRound`, `CountCards`, `CreateEffect`, `DiscardCard`, `ForceDiscard`, `ForceDiscardOrDefeat`, `GainCoins`, `MayRepeatOnce`, `MoveSequence`, `MoveUnit`, `PlaceUnit`, `PushUnit`, `RecordHex`, `RetrieveCard`, `Select` (targets UNIT, UNIT_OR_TOKEN, HEX, CARD, NUMBER; cards only from HAND and DISCARD), `SetContextFlag`, `SwapUnits`.
- **Steps that exist in Rust and no card exercised:** `DefeatUnit`, `RemoveUnit`, `SetActor` (the engine uses it in defense), `CheckPassiveAbilities` with any trigger (the engine fires `before_action`, `before_attack`, `before_movement`, `before_skill`, `before_defense`, `after_attack`, `after_movement`, `after_basic_skill`, `after_basic_action`, `after_primary_action`, `after_resolve_card`, `after_card_discard`, `after_push`; only `after_place_marker`, `after_laugh` and `before_prepare_spellbook` are missing), `FlipTieBreakerCoin`, `FastTravelSequence`/`FastTravelUnit`, `CheckLanePush`.
- **Filters checked:** `AdjacencyToContext`, `AdjacentSpawnPoint`, `CanBeMovedByActor`, `ExcludeIdentity`, `HasEmptyNeighbor`, `InStraightLine`, `LineBehindTarget`, `Obstacle`, `Or`, `PlayedCard`, `Range`, `SpawnPoint`, `StraightLinePath`, `Team`, `UnitType`, plus `ChargeAnchor`. They exist with no use in a card: `Immunity` (`SelectStep` applies it on its own), `MovementPath` (used by 21 heroes as an explicit filter), `FastTravelDestination`.
- **Effect hooks:** only `build_steps`, `build_defense_steps` and `get_passive_steps` (with `get_passive_config`). `should_offer_passive`, `build_on_block_steps`, `get_stat_auras`, `get_movement_aura`, `get_action_prevention_reason`, `plays_two_cards` and `on_ultimate_unlocked` stop with `not ported` when the effect overrides them.
- **Tokens:** the 15 types exist in the enum and in the supply (`EntityKind::Token(TokenType)`, 35 entities created in the game), and mines already let units pass. Missing are the token attributes (owner, passable, flipped, persists at the end of the round, immune to enemy actions) and the whole life cycle: place, remove, move, clear at the end of the round (`end_phase.rs` stops), spawn or respawn on top of a token (same).
- **State that `State` does not have yet** (Python snapshots with this are skipped): markers (`state.markers`), `rune_slots`, `wish_cast_count`, hero pieces (`piece_supply`, `acting_piece_id`), `extra_turn_card`, `pending_second_cards`, `planning_done`, `turn_discard_log`, `card_guess`, `card_reveal`, `individual_winner_id`/`victory_condition`, and in the cards `initiative_override`, `is_active`, `enraged_active_override`, `metadata`.

## 3. Overview of the heroes

Group: **pool** (the server's hero list), **playtest** (Cordelia: outside the default list, playable), **test** (Knight and Rogue). Stars are the difficulty from `HERO_DIFFICULTY_STARS`. 'New pieces' are steps and filters that Rust does not have; 'excl.' is how many only this hero uses and how many Python lines they add up to. 'Own mechanics' is the manual count of engine things that only he asks for (an effect type Rust does not read yet, new state, hook, new entity); **size** = (lines of effects + Python lines of the exclusive pieces + 150 × own mechanics) ÷ 558 (the lines of `arien_effects.py`), so Arien = 1.0. It is a comparison ruler, not hours.

| Hero | Group | ★ | Effects | Lines | New steps | New filters | Excl. (pieces / lines) | Own mechanics | Size |
|---|---|---|---|---|---|---|---|---|---|
| Rogue | test | - | 3 | 76 | 2 | 0 | 0 / 0 | 1 | 0.4 |
| Garrus | pool | 2 | 18 | 498 | 3 | 1 | 0 / 0 | 0 | 0.9 |
| Sabina | pool | 1 | 18 | 552 | 4 | 1 | 0 / 0 | 0 | 1.0 |
| Widget | pool | 3 | 18 | 572 | 5 | 2 | 0 / 0 | 0 | 1.0 |
| Swift | pool | 3 | 18 | 494 | 3 | 2 | 0 / 0 | 1 | 1.2 |
| Misa | pool | 2 | 18 | 511 | 1 | 3 | 0 / 0 | 1 | 1.2 |
| Silverarrow | pool | 2 | 18 | 520 | 2 | 1 | 1 / 55 | 1 | 1.3 |
| Brynn | pool | 3 | 17 | 544 | 2 | 2 | 1 / 57 | 1 | 1.3 |
| Wasp | pool | 1 | 18 | 624 | 5 | 2 | 0 / 0 | 1 | 1.4 |
| Xargatha | pool | 1 | 18 | 585 | 2 | 1 | 1 / 49 | 1 | 1.4 |
| Cutter | pool | 3 | 18 | 506 | 5 | 3 | 3 / 131 | 1 | 1.4 |
| Wuk | pool | 3 | 18 | 647 | 5 | 4 | 0 / 0 | 1 | 1.4 |
| Rowenna | pool | 2 | 18 | 765 | 2 | 2 | 0 / 0 | 1 | 1.6 |
| Ignatia | pool | 4 | 17 | 693 | 3 | 5 | 1 / 75 | 1 | 1.6 |
| Mortimer | pool | 3 | 18 | 958 | 5 | 3 | 0 / 0 | 0 | 1.7 |
| Mrak | pool | 3 | 17 | 402 | 4 | 6 | 4 / 300 | 2 | 1.8 |
| Whisper | pool | 2 | 18 | 680 | 4 | 4 | 2 / 197 | 1 | 1.8 |
| Takahide | pool | 4 | 20 | 488 | 3 | 2 | 1 / 119 | 3 | 1.9 |
| Tali | pool | 3 | 18 | 627 | 7 | 1 | 1 / 136 | 2 | 1.9 |
| Hanu | pool | 3 | 18 | 380 | 5 | 4 | 3 / 241 | 3 | 1.9 |
| Dodger | pool | 1 | 18 | 603 | 4 | 3 | 1 / 32 | 3 | 1.9 |
| Tigerclaw | pool | 1 | 18 | 820 | 4 | 2 | 3 / 115 | 1 | 1.9 |
| Emmitt | pool | 4 | 18 | 584 | 6 | 7 | 4 / 95 | 3 | 2.0 |
| Bain | pool | 2 | 18 | 560 | 6 | 3 | 5 / 273 | 2 | 2.0 |
| Ursafar | pool | 2 | 18 | 640 | 8 | 1 | 2 / 85 | 3 | 2.1 |
| Trinkets | pool | 3 | 18 | 523 | 9 | 0 | 2 / 86 | 4 | 2.2 |
| Cordelia | playtest | 2 | 18 | 655 | 4 | 2 | 2 / 109 | 3 | 2.2 |
| Min | pool | 2 | 18 | 699 | 7 | 1 | 2 / 125 | 4 | 2.6 |
| Razzle | pool | 4 | 18 | 535 | 6 | 3 | 6 / 480 | 3 | 2.6 |
| Snorri | pool | 4 | 18 | 765 | 8 | 2 | 5 / 268 | 3 | 2.7 |
| Gydion | pool | 4 | 24 (22 spells) | 807 | 9 | 7 | 6 / 351 | 4 | 3.2 |
| NebKher | pool | 4 | 18 | 723 | 8 | 5 | 5 / 407 | 6 | 3.6 |

Lines = the effects' code without comments and docstrings. Knight has no effects file (3 cards, `knight_*` ids with no registered effect), so he does not appear.

## 4. New pieces used by 2 or more heroes (the architect does these first)

They only count heroes with a real game (the 31 above); Rogue enters the numbers in parentheses when something changes. These are the pieces the devs would duplicate if each one built their own.

### 4.1 The foundation groups

| Group | Content | Heroes | Py lines | Notes and where Rust stops today |
|---|---|---|---|---|
| **F1** | Utility steps: count, repeat for each, choose several, collect | 28: Garrus, Sabina, Swift, Misa, Silverarrow, Brynn, Wasp, Xargatha, Cutter, Wuk, Rowenna, Ignatia, Mortimer, Whisper, Tali, Hanu, Tigerclaw, Dodger, Emmitt, Bain, Ursafar, Trinkets, Cordelia, Min, Razzle, Snorri, Gydion, NebKher | 696 | Small, generic steps. Rust has `CountCards`, `CheckContextCondition`, `RecordHex`, `SetContextFlag` and `MayRepeatOnce` (the `MayRepeat` struct already has `max_repeats`). `ForEachStep` and `MultiSelectStep` are the heavy ones: they walk a list in the context and choose several. |
| **F2** | Generic filters | 26: Garrus, Sabina, Swift, Misa, Silverarrow, Brynn, Wasp, Cutter, Wuk, Rowenna, Ignatia, Mortimer, Mrak, Whisper, Takahide, Tali, Hanu, Dodger, Emmitt, Bain, Ursafar, Cordelia, Razzle, Snorri, Gydion, NebKher | 612 | Filters. Rust only has `Or` and the special case `ChargeAnchor` of the `CountMatch` family; `And`, the general `CountMatch` and `CardsInContainer` (which looks at hand, discard, played cards, deck) are missing and are the most used. |
| **F3** | Tokens on the board | 11: Widget, Wuk, Ignatia, Mortimer, Mrak, Tali, Emmitt, Trinkets, Min, Gydion, NebKher | 470 | Tokens on the board: place (`PlaceTokenStep` with `existing_token_key`, `hex_key`, `output_key`), remove, move (the token can push), place in a batch with spacing, `TokenTypeFilter`, token attributes, clearing at the end of the round, spawn and respawn on top of a token, snapshot (`snapshot`) of a token on the board, token `TargetType`. Where Rust stops today: `end_phase.rs` (clear tokens; spawn and respawn on top of a token), `card_steps.rs` (`clear` with a token next to it). |
| **F4** | Nested action (perform another card's primary action) | 6: Garrus, Widget, Swift, Cutter, Tali, Ursafar | 217 | Nested action: perform another card's primary action in the middle of an action (`PerformPrimaryActionStep`), with the abort and the restoration of the context. Where Rust stops today: `engine.rs` ('abort with nested action', 'abort with action-context stack'). NebKher uses the variant `PerformCardActionStep`. |
| **F5** | Effect with an end-of-turn trigger (`DELAYED_TRIGGER`) | 9: Swift, Silverarrow, Xargatha, Tali, Hanu, Emmitt, Bain, Min, NebKher | - | Effect with an end-of-turn trigger: `DELAYED_TRIGGER` and `CreateEffectStep.finishing_steps` (steps that run when the effect expires, `FinishedExpiringEffectStep`). Rust has no query at all and `collect_turn_expiry` says that no ported effect has `finishing_steps`. Includes the new fields of `CreateEffectStep` (4.6). |
| **F6** | Cards: played/deck, swap, name a color | 10: Garrus, Widget, Takahide, Tali, Tigerclaw, Emmitt, Ursafar, Min, Snorri, NebKher | 170 | Cards outside the hand and the discard: the card `SelectStep` only accepts HAND and DISCARD (`not_ported` for PLAYED and DECK), plus `SwapCardStep`, `ForceDiscardByColorStep`, `ChooseCardColorStep`, `DiscardCardStep(source=PLAYED)`, card states in the filter. |
| **F7** | Card effect hooks | 14: Garrus, Sabina, Widget, Swift, Wasp, Xargatha, Cutter, Tali, Tigerclaw, Trinkets, Cordelia, Min, Snorri, Gydion | - | Card effect hooks: `should_offer_passive` (10 heroes), `build_on_block_steps` (3), `get_stat_auras` (3), `get_movement_aura` (1), `get_passive_configs` (1), `get_action_prevention_reason` (1). Today each one stops with `not ported` in `effects/mod.rs`, `combat.rs` or `steps.rs`. |
| **F8** | Markers | 2: Tigerclaw, Bain | 130 | Markers: `PlaceMarkerStep`, `RemoveMarkerStep`, `HasMarkerFilter`, `state.markers` (singleton, leaves at the end of the round and if the bearer is defeated), the effects on the stats (`rules.rs`, item 4 'Markers' empty today), the `after_place_marker` trigger. Bain and Tigerclaw (and Rogue, a test hero). |
| **F9** | Minions and zones | 4: Xargatha, Whisper, Dodger, Gydion | 383 | Minions and zones: `RespawnMinionAtHexStep`, `BattleZoneFilter`, `SpawnPointTeamFilter`, `MinionTypesFilter`. |
| **F10** | Effects with a ready query and no check | 10: Misa, Whisper, Tali, Hanu, Dodger, Emmitt, Trinkets, Cordelia, Min, Snorri | - | Creation of effects whose query is already written in Rust but no game exercised: `AREA_STAT_MODIFIER` (`rules.rs`), `IMMUNITY_ENEMY_ACTIONS` (`combat.rs`), `DOUBLE_ITEMS` (`rules.rs`). Asks for a parity-check test (record a game in which the effect appears), not new code. |
| **F11** | Paired displacement | 2: Widget, Hanu | 205 | Paired displacement: `CoDirectionalDragStep` and `CoMoverValidHexFilter`. Hanu and Widget. |

### 4.2 Steps that Rust does not have and 2+ heroes use

| Step | Heroes | Python (file:line, lines) | Group |
|---|---|---|---|
| `CountStep` | 12: Brynn, Garrus, Ignatia, Min, Mortimer, Razzle, Rowenna, Sabina, Snorri, Tigerclaw, Whisper, Xargatha | `utility.py:687` (64) | F1 |
| `ForEachStep` | 12: Cordelia, Dodger, Emmitt, Min, NebKher, Sabina, Swift, Trinkets, Ursafar, Wasp, Whisper, Wuk | `utility.py:967` (46) | F1 |
| `PlaceTokenStep` | 10: Gydion, Ignatia, Min, Mortimer, Mrak, NebKher, Tali, Trinkets, Widget, Wuk | `markers.py:115` (131) | F3 |
| `MultiSelectStep` | 8: Dodger, Min, Sabina, Swift, Trinkets, Ursafar, Wasp, Whisper | `selection.py:469` (171) | F1 |
| `MayRepeatNTimesStep` | 6: Garrus, Sabina, Tali, Trinkets, Wasp, Wuk | `utility.py:342` (92) | F1 |
| `PerformPrimaryActionStep` | 6: Cutter, Garrus, Swift, Tali, Ursafar, Widget | `cards.py:1767` (217) | F4 |
| `RemoveTokenStep` | 6: Emmitt, Gydion, Min, Mortimer, Widget, Wuk | `markers.py:81` (32) | F3 |
| `CheckUnitTypeStep` | 5: Rowenna, Silverarrow, Snorri, Ursafar, Wasp | `utility.py:613` (39) | F1 |
| `CollectUnitsStep` | 4: Cordelia, Emmitt, NebKher, Wuk | `utility.py:753` (50) | F1 |
| `ForceDiscardByColorStep` | 4: NebKher, Snorri, Takahide, Tali | `cards.py:502` (54) | F6 |
| `CheckUnitFiltersStep` | 3: Brynn, Gydion, Trinkets | `utility.py:856` (28) | F1 |
| `ComputeHexStep` | 3: Bain, Cutter, Tigerclaw | `utility.py:906` (59) | F1 |
| `SwapCardStep` | 3: Emmitt, Snorri, Takahide (+Rogue) | `cards.py:931` (73) | F6 |
| `AddContextValueStep` | 2: Mortimer, Razzle | `utility.py:94` (16) | F1 |
| `CheckDistanceStep` | 2: Misa, Trinkets | `utility.py:229` (54) | F1 |
| `CheckTargetDefeatedStep` | 2: Hanu, Ursafar | `combat.py:428` (27) | F1 |
| `ChooseCardColorStep` | 2: NebKher, Tali | `selection.py:1040` (43) | F6 |
| `CoDirectionalDragStep` | 2: Hanu, Widget | `movement.py:1403` (87) | F11 |
| `CombineBooleanContextStep` | 2: Ursafar, Wasp | `utility.py:654` (31) | F1 |
| `MoveTokenStep` | 2: Mortimer, Widget | `markers.py:877` (69) | F3 |
| `PlaceMarkerStep` | 2: Bain, Tigerclaw (+Rogue) | `markers.py:948` (82) | F8 |
| `PlaceTokenBatchStep` | 2: Emmitt, Mrak | `markers.py:288` (229) | F3 |
| `RecordTargetStep` | 2: Tali, Trinkets | `utility.py:141` (19) | F1 |
| `RespawnMinionAtHexStep` | 2: Dodger, Gydion | `combat.py:1197` (291) | F9 |

### 4.3 Filters that Rust does not have and 2+ heroes use

| Filter | Heroes | Python (file:line, lines) | Group |
|---|---|---|---|
| `CardsInContainerFilter` | 11: Bain, Cordelia, Dodger, Emmitt, Gydion, NebKher, Rowenna, Takahide, Tali, Whisper, Wuk | `filters_cards.py:79` (38) | F2 |
| `CountMatchFilter` | 10: Cutter, Gydion, Ignatia, Misa, Mortimer, Mrak, NebKher, Razzle, Silverarrow, Wuk | `filters_composite.py:56` (80) | F2 |
| `TokenTypeFilter` | 8: Emmitt, Ignatia, Min, Mortimer, Mrak, NebKher, Widget, Wuk | `filters_units.py:149` (9) | F3 |
| `AndFilter` | 7: Brynn, Gydion, Hanu, Ignatia, Mortimer, Snorri, Whisper | `filters_composite.py:37` (17) | F2 |
| `AdjacencyFilter` | 5: Cordelia, Hanu, Rowenna, Sabina, Ursafar | `filters_units.py:180` (75) | F2 |
| `BattleZoneFilter` | 3: Dodger, Gydion, Whisper | `filters_hex.py:587` (24) | F9 |
| `HasUnresolvedCardFilter` | 3: Emmitt, Hanu, Takahide | `filters_cards.py:21` (14) | F2 |
| `NotInStraightLineFilter` | 3: Ignatia, Swift, Wasp | `filters_geometry.py:90` (46) | F2 |
| `RelativeDistanceFilter` | 3: Garrus, Misa, Wasp | `filters_geometry.py:532` (54) | F2 |
| `AdjacentToTerrainFilter` | 2: Mrak, Swift | `filters_hex.py:287` (43) | F2 |
| `BetweenHexesFilter` | 2: Misa, Wuk | `filters_geometry.py:792` (52) | F2 |
| `ClearLineOfSightFilter` | 2: Bain, Cutter | `filters_geometry.py:588` (82) | F2 |
| `CoMoverValidHexFilter` | 2: Hanu, Widget | `filters_geometry.py:672` (118) | F11 |
| `HasStraightLineDestinationFilter` | 2: Emmitt, Ignatia | `filters_geometry.py:249` (52) | F2 |
| `MinionTypesFilter` | 2: Gydion, Xargatha | `filters_units.py:160` (18) | F9 |
| `SameDirectionFromOriginFilter` | 2: Cutter, Mrak | `filters_geometry.py:367` (59) | F2 |
| `SpawnPointTeamFilter` | 2: Dodger, Gydion | `filters_hex.py:613` (50) | F9 |

### 4.4 Active effect types

State in Rust: **checked** (a ported hero creates it and the parity check passes through it: recorded game or `tests/active.rs`), **query ready** (read in Rust, no ported card creates it), **stops** (Rust queries it and halts with `not ported`; the point is in the column), **no query** (exists in the enum, nothing reads it: a ported hero would create the effect and it would be silently ignored). Heroes: who creates the type, directly or through an engine step.

| Type | State in Rust | Where Rust stops | Query in Python | Heroes |
|---|---|---|---|---|
| `DELAYED_TRIGGER` | no query | - | cards.py, effects.py | 8: Bain, Emmitt, Hanu, Min, Silverarrow, Swift, Tali, Xargatha |
| `AREA_STAT_MODIFIER` | query ready | - | stats.py | 5: Cordelia, Dodger, Misa, Tali, Trinkets |
| `IMMUNITY_ENEMY_ACTIONS` | query ready | - | effects.py, rules.py | 4: Emmitt, Hanu, Snorri, Whisper |
| `ATTACK_IMMUNITY` | checked | - | filters_units.py, rules.py | 2: Gydion, Tigerclaw |
| `MOVEMENT_ZONE` | checked | - | movement.py, validation_movement.py | 2: Garrus, Silverarrow |
| `AFTER_CARDS_PLAYED_TRIGGER` | stops | `phases.rs` (triggers on resolution) | effect_manager.py, phases.py | 1: NebKher |
| `BASIC_ACTION_STAT_BONUS` | stops | `rules.rs` (`computed_stat`, needs `performing_card`) | stats.py | 1: Cordelia |
| `CONTROL_NEXT_ACTION` | stops | `engine.rs` (action control) | effects.py, handler.py | 1: Hanu |
| `DISCARD_SHIELD` | stops | `card_steps.rs` (`ForceDiscard`), `combat.rs` (reaction) | effects.py | 1: Mrak |
| `DOUBLE_ITEMS` | query ready | - | stats.py | 1: Min |
| `EMPTY_HEX_OBSTACLE` | stops | `rules.rs` (`is_obstacle_for_actor`) | validation_terrain.py | 1: Takahide |
| `ENRAGED` | no query | - | inside the hero's script | 1: Ursafar |
| `EQUILIBRIUM` | no query | - | inside the hero's script | 1: Ignatia |
| `ILLUSION_MINION_EQUIVALENCE` | no query | - | rules.py | 1: NebKher |
| `LOS_BLOCKER` | stops | `steps.rs` (`can_be_targeted`) | validation_targeting.py | 1: Min |
| `MINION_BATTLE_EXCLUSION` | stops | `end_phase.rs` (`MinionBattle`) | combat.py | 1: Wuk |
| `MINION_DEFEAT_BOUNTY` | stops | `combat.rs` (minion defeat, 2 points) | effect_manager.py | 1: Swift |
| `MINION_PROTECTION` | checked | - | combat.py | 1: Tali |
| `MOVEMENT_AURA_ZONE` | stops | `steps.rs` (`MoveSequence`) | movement.py (`get_active_aura_effects`) | 1: Silverarrow |
| `PETRIFY` | no query | - | validation_terrain.py | 1: Xargatha |
| `PLACEMENT_PREVENTION` | checked | - | validation_displacement.py | 1: Wasp |
| `PRE_ACTION_DISCARD` | stops | `steps.rs` (`ResolvePreActionDiscard`) | cards.py | 1: Trinkets |
| `PRE_ACTION_MOVEMENT` | stops | `steps.rs` (`ResolvePreActionMovement`) | movement.py | 1: Misa |
| `REPEAT_PREVENTION` | stops | `card_steps.rs` (`MayRepeat`) | validation_actions.py | 1: Dodger |
| `REVERSED_INITIATIVE` | stops | `phases.rs` (initiative order) | phases.py | 1: Emmitt |
| `STATIC_BARRIER` | stops | `rules.rs` (`is_obstacle_for_actor`) | effect_manager.py, validation_terrain.py | 1: Wasp |
| `TOPOLOGY_ISOLATION` | stops | same as TOPOLOGY_SPLIT | topology.py | 1: NebKher |
| `TOPOLOGY_SPLIT` | stops | 9 points: `rules.rs`, `filters.rs`, `card_steps.rs`, `active.rs`, `end_phase.rs` | topology.py | 1: NebKher |
| `TARGET_PREVENTION` | checked | - | - | none to port (only Arien) |

Only `DELAYED_TRIGGER` (8 heroes), `AREA_STAT_MODIFIER` (5) and `IMMUNITY_ENEMY_ACTIONS` (4) are created by 2 or more heroes to port; the other types belong to a single hero. Hanu's three (`CONTROL_NEXT_ACTION`, `DELAYED_TRIGGER`, `IMMUNITY_ENEMY_ACTIONS`) come from engine steps (`ScheduleActionControlStep`, `ScheduleJourneyReturnStep`, `SetCardInitiativeStep`), not from his script. `TARGET_PREVENTION` belongs only to Arien. Tokens and markers are in section 5.

### 4.5 Hooks and passive triggers

| Hook | Effects | Heroes (effects) | State in Rust |
|---|---|---|---|
| `should_offer_passive` | 10 | 10: Cordelia, Cutter, Garrus, Gydion, Min, Snorri, Swift, Tali, Tigerclaw, Widget | stops (`steps.rs`) |
| `get_stat_auras` | 3 | 3: Sabina, Trinkets, Xargatha | stops (`effects/mod.rs`) |
| `build_on_block_steps` | 9 | 3: Snorri (3), Tigerclaw (4), Wasp (2) | stops (`combat.rs`) |
| `get_action_prevention_reason` | 1 | 1: Cordelia | stops (`effects/mod.rs`) |
| `get_passive_configs` | 1 | 1: Snorri | exists (data) |
| `get_movement_aura` | 1 | 1: Xargatha | stops (`steps.rs`) |

Also per hero: `plays_two_cards` (Emmitt, the ultimate) and `on_ultimate_unlocked` (Takahide and Ursafar), both stop in Rust (`phases.rs`, `end_phase.rs`). The effects that only override `build_steps`, `build_defense_steps` and `get_passive_steps` already have a place in Rust.

Passive triggers used by the heroes to port (all fired by the Rust engine, except the three marked):

| Trigger | Heroes |
|---|---|
| `after_attack` | 2: Min, Tali |
| `after_basic_action` | 2: Swift, Tigerclaw |
| `after_card_discard` | 2: Cordelia, Garrus |
| `before_action` | 2: Silverarrow, Snorri |
| `after_basic_skill` | 1: Wasp |
| `after_laugh` (Rust does not fire it) | 1: NebKher |
| `after_movement` | 1: Widget |
| `after_place_marker` (Rust does not fire it) | 1: Bain |
| `after_primary_action` | 1: Cutter |
| `after_push` | 1: Sabina |
| `after_resolve_card` | 1: Wuk |
| `before_defense` | 1: Snorri |
| `before_prepare_spellbook` (Rust does not fire it) | 1: Gydion |

### 4.6 New fields of `CreateEffectStep` and new state

Arguments of `CreateEffectStep` that Arien and Brogan do not use. The fields marked with `*` do not exist yet in Rust's `ActiveEffect` (the recorder lists them as not modeled and skips the snapshot): `token_id`, `subject_id`, `granted_passive_effect_id`, `passive_uses_this_turn`, `marker_type`, `split_axis`, `split_value`, `isolated_hex`, `named_color`, `barrier_radius`, `barrier_origin_id`, `sacrifice_origin_token`, `discard_or_defeat`, `finishing_steps`, `grants_pass_through_obstacles`, `controlled_card_id`.

| Argument | Heroes |
|---|---|
| `finishing_steps`* | 8: Bain, Emmitt, Min, NebKher, Silverarrow, Swift, Tali, Xargatha |
| `stat_value` | 5: Cordelia, Dodger, Misa, Tali, Trinkets |
| `is_token_effect` | 3: Min, Tali, Trinkets |
| `origin_id_key` | 3: Min, Tali, Trinkets |
| `apply_stat_value_only_if_result_at_least` | 1: Cordelia |
| `barrier_origin_id`* | 1: Wasp |
| `barrier_radius`* | 1: Wasp |
| `basic_attacks_only` | 1: Gydion |
| `discard_or_defeat`* | 1: Trinkets |
| `granted_passive_effect_id`* | 1: Cordelia |
| `grants_pass_through_obstacles`* | 1: Silverarrow |
| `isolated_hex`* | 1: NebKher |
| `named_color_key`* | 1: NebKher |
| `non_basic_attacks_only` | 1: Gydion |
| `protected_minion_types` | 1: Tali |
| `sacrifice_origin_token`* | 1: Tali |
| `source_card_id` | 1: Gydion |
| `split_axis`* | 1: NebKher |
| `split_value`* | 1: NebKher |
| `use_context_card` | 1: Gydion |

New state in the game (none of this exists today in Rust's `State`):

| State | Heroes | Where in Python |
|---|---|---|
| Markers (`state.markers`; Bounty, Poison, Venom) | Bain, Tigerclaw (and Rogue) | `domain/models/marker.py`, `steps/markers.py` |
| Runes (`hero.rune_slots`) | Snorri | `steps/markers.py:1067` |
| Spellbook, `wish_cast_count` | Gydion | `steps/spells.py` |
| Hero pieces (`piece_supply`, `acting_piece_id`, `misc_entities`) | Razzle | `engine/hero_pieces.py`, `steps/pieces.py` |
| Turret (entity on the board) | Trinkets | `steps/markers.py:787`, `domain/models/token.py` |
| Two cards in the turn (`pending_second_cards`, `planning_done`, `extra_turn_card`) | Emmitt | `engine/phases.py`, `engine/session.py` |
| `turn_discard_log` | Emmitt | `steps/cards.py` |
| `card_guess`, `card_reveal` (and the per-player view) | Bain, Cordelia | `steps/selection.py`, `steps/cards.py` |
| `individual_winner_id`, `victory_condition` | Cutter | `steps/cards.py:1644`, `steps/combat.py` |
| On the card: `initiative_override` | Hanu | `steps/cards.py:90` |
| On the card: `is_active`, `enraged_active_override`, `metadata` | Ursafar (and Takahide's snapshot) | `domain/models/card.py` |
| Token attributes (owner, passable, flipped, persists, immune) | 11 token heroes | `domain/models/token.py` |

## 5. Special mechanics, by theme

Each item says who uses it and what Rust already has or where it stops.

- **Illusions** (NebKher): Illusion token that counts as a friendly minion for whoever acts (`ILLUSION_MINION_EQUIVALENCE`, `rules.py:636`; also `filters_units.py`, `stats.py`, `selection.py`). Rust has `is_illusion` and stops in `TeamFilter`, `UnitTypeFilter`, `SelectStep` and `minion_defense_modifier` when there is an illusion on the board.
- **Mines** (Min): `MINE_BLAST` and `MINE_DUD` placed flipped, passable by everyone; when moving over one, the mine leaves and the bomb makes a discard (`TriggerMineStep`, `MinePathChoiceStep`). Rust already treats a mine as passable (`is_passable_token`) and already shuffles the types at creation, but stops in `MoveUnit`/`PushUnit` when there is a mine on the board.
- **Board split** (NebKher; Emmitt, Cordelia and Razzle only call the service): Crack in Reality and Shift Reality. `TopologyService` (`engine/topology.py`) cuts the board along a line and isolates the caster. Rust has `topology_active` and stops at 9 points (`rules.rs`, `filters.rs`, `card_steps.rs`, `active.rs`, `end_phase.rs`). Cordelia and Razzle use `topology_distance` and Emmitt `get_topology_service`: with no active split it is the ordinary distance, so only NebKher requires the topology for real.
- **Action control** (Hanu): `CONTROL_NEXT_ACTION` (`engine/handler.py:235`, `steps/effects.py:416`): he chooses the target's next action. The `session` remaps inputs by `context['controlled_hero_id']`. Rust stops in `engine.rs`.
- **Two cards per turn** (Emmitt, in the ultimate): Planning accepts a second card, the player marks 'ready' and then retrieves one of the unresolved ones. Touches `phases.py`, `session.py`, `overrides.py`. Rust stops in `phases.rs` (2 points).
- **Initiative** (Emmitt, Hanu, Ignatia): Emmitt creates `REVERSED_INITIATIVE`, Hanu uses `SetCardInitiativeStep`, Ignatia uses the tie-breaker coin. The resolution order comes from `phases.py:364`; Rust stops in `phases.rs`. `FlipTieBreakerCoin` already exists.
- **Items** (Min, Dodger, Snorri): Min: `ConvertCardToItemStep` and `DOUBLE_ITEMS`; Dodger: `GainItemStep`; Snorri: `SwapItemCardStep`. Rust already keeps `items` in `HeroState` and `CardState::Item`. The `DOUBLE_ITEMS` query is ready.
- **Ultimate with an effect on unlock** (Takahide (`ready_for_war`) and Ursafar (`unbound_fury`)): `on_ultimate_unlocked` runs when the hero reaches level 8 (`steps/phases.py:273`). Rust stops in `end_phase.rs`. The other ultimates are passives, auras or text read by the cards (none requires a hook on unlock).
- **Ultimate that changes an engine rule outside the script** (Dodger, Brynn, Rowenna, Cordelia, Emmitt, Hanu, Mrak): Each one has a point of engine code that queries the hero's ultimate: Dodger in the hex filters, Brynn in `AdjacentToObstaclesFilter`, Rowenna in range, Cordelia in the action prohibition, Emmitt in the two cards, Hanu in action control, Mrak in `OfferRockUltimateStep`. See each one's sheet.
- **Markers** (Bain (Bounty), Tigerclaw (Poison) and Rogue (Venom, test)): Singleton per type, goes from hero to hero and returns at the end of the round. Bounty is worth an extra life on defeat. Poison/Venom add to attack, defense and initiative.
- **Runes** (Snorri): Four markers under the four turn slots; the rune below the current turn's slot is 'active'. The ultimate activates a second one.
- **Several bodies** (Razzle): The hero is 1 to 5 pieces that share hand, deck and discard, act one at a time (`acting_piece_id`) and all vanish if one falls.
- **Spellbook** (Gydion): The 22 spells stay outside the hand (`SPELLBOOK`/`OUTSIDE_SPELLBOOK`), cast by `CastSpellStep`; `Wish` three times wins the game.
- **Turret** (Trinkets): A single piece on the board, its own entity (`TURRET_ID`), obstacle, used as the origin of a radius.
- **Alternative victory** (Cutter, with 13 coins, and Gydion, with 3 Wish): End of game outside the lives rule (`individual_winner_id`, `victory_condition`).
- **Card states by effect** (Ursafar, Takahide, Min, Tali): Ursafar: `is_active_base`, `enraged_active_override`; Takahide: swap with the deck; Min: `RETIRED`; Tali: 'is in the discard'. Python's snapshot flags `carta X: estado de efeito` (card X: effect state; this is the fixture string, in Portuguese) and the stretch is skipped.
- **Tie-breaker coin as a card rule** (Ignatia): Each card has text per side of the coin; the Equilibrium effect lets you choose the side. The query stays in the script.
- **Hidden information** (Bain, Cordelia, Takahide, Snorri): Bain: `card_guess`; Cordelia: `card_reveal`; Takahide and Snorri: face-down cards (`include_facedown`). The per-player view (`views.py`) needs to know what to show; it is part of the server, not of the rules engine.

## 6. Proposed batches

A batch is what a dev ports in sequence: its heroes share pieces (F groups) or share an area of the engine. Between batches no new piece in common is left, because everything that 2 or more heroes use is in the foundation (section 4). The order goes from easiest to hardest by the size in section 3 and by what each batch needs from the foundation. 'Size' adds up that of the batch's heroes (Arien = 1.0).

| Batch | Name | Heroes | Foundation needed | Size | Lines of effects | Why together | Own mechanics | Engine files it touches |
|---|---|---|---|---|---|---|---|---|
| 1 | Generic | Rowenna, Brynn, Misa | F1, F2, F10 | 4.2 | 1820 | only generic pieces; none needs a token, an end-of-turn effect or a hook | Misa: `PRE_ACTION_MOVEMENT`; Brynn: ultimate's filter; Rowenna: ultimate's stat | `steps.rs`, `filters.rs`, `rules.rs` |
| 2 | Effect hooks | Sabina, Wasp, Cordelia | F1, F2, F7, F10 | 4.6 | 1831 | the F7 hooks: value aura, `build_on_block_steps`, `should_offer_passive`, action prohibition | Sabina: aura + `after_push`; Wasp: `STATIC_BARRIER` and reflection; Cordelia: `BASIC_ACTION_STAT_BONUS`, granted passive (playtest) | `effects/mod.rs`, `combat.rs`, `rules.rs` |
| 3 | Simple tokens | Mortimer, Wuk, Ignatia | F1, F2, F3 | 4.8 | 2298 | a token of a single type, with no extra state | Wuk: `MINION_BATTLE_EXCLUSION`; Ignatia: `EQUILIBRIUM` and Magma trail; Mortimer: Zombie that persists | `end_phase.rs`, `state.rs` (tokens) |
| 4 | Minions, zones and end of turn | Xargatha, Dodger, Whisper | F1, F2, F5, F7, F9, F10 | 5.2 | 1868 | all three use F9 (spawn a minion, battle zone, spawn point) | Xargatha: `PETRIFY`, auras, `DELAYED_TRIGGER`; Dodger: ultimate in the hex filters, `REPEAT_PREVENTION`, item; Whisper: `ForceDefenseCardMovement` | `filters.rs`, `rules.rs`, `card_steps.rs` |
| 5 | Nested action | Garrus, Swift, Cutter, Silverarrow | F1, F2, F4, F5, F6, F7 | 4.8 | 2018 | F4 (`PerformPrimaryActionStep`) and ultimate passives that repeat an action | Swift: `MINION_DEFEAT_BOUNTY`; Cutter: individual victory; Silverarrow: `MOVEMENT_AURA_ZONE` | `engine.rs`, `combat.rs`, `steps.rs` |
| 6 | Markers and cards | Bain, Tigerclaw, Takahide | F1, F2, F5, F6, F7, F8 | 5.9 | 1868 | markers (F8) and cards outside the hand (F6) | Bain: Bounty and guess the color; Tigerclaw: Poison, `StealCoins`, blocks; Takahide: `on_ultimate_unlocked`, empty-hex obstacle, swap with the deck | `rules.rs` (markers), `state.rs`, `end_phase.rs` |
| 7 | Support tokens | Widget, Mrak, Trinkets | F1, F2, F3, F4, F6, F7, F10, F11 | 5.0 | 1497 | tokens with their own rule (Pyro, Rock, Barrier) and the turret | Mrak: `DISCARD_SHIELD`, rock ultimate; Trinkets: turret and `PRE_ACTION_DISCARD`; Widget: `CoDirectionalDrag` | `combat.rs`, `card_steps.rs`, `steps.rs`, `state.rs` (turret) |
| 8 | Card states and runes | Ursafar, Snorri | F1, F2, F4, F6, F7, F10 | 4.8 | 1405 | card state by effect (Ursafar) and runes (Snorri); both use F4/F6 and `on_block`/ultimate passives | Ursafar: `ENRAGED`, `on_ultimate_unlocked`, extra life; Snorri: `rune_slots`, two passives, oaths, items | `end_phase.rs`, `state.rs`, `combat.rs` |
| 9 | Complex tokens | Min, Tali | F1, F2, F3, F4, F5, F6, F7, F10 | 4.5 | 1326 | tokens with an effect attached to them (Grenade, Ice, Totem) and mine and protection protocols | Min: mines, `LOS_BLOCKER`, `ConvertCardToItem`; Tali: Ice/Totem with `is_token_effect`, `sacrifice_origin_token`, `DirectionalMoveUnits` | `steps.rs`, `card_steps.rs`, `combat.rs`, `active.rs` |
| 10 | Time and order | Hanu, Emmitt | F1, F2, F3, F5, F6, F10, F11 | 3.9 | 964 | both touch initiative, planning and session; `DELAYED_TRIGGER` and `IMMUNITY_ENEMY_ACTIONS` in common | Hanu: action control; Emmitt: two cards, reversed initiative, Glitch | `phases.rs`, `engine.rs`, session |
| 11 | NebKher | NebKher | F1, F2, F3, F5, F6 | 3.6 | 723 | illusions, topology, card of the previous slot: the most expensive hero | everything | `filters.rs`, `rules.rs`, `active.rs`, `combat.rs`, `phases.rs`, `end_phase.rs`, `card_steps.rs` |
| 12 | Gydion | Gydion | F1, F2, F3, F7, F9 | 3.2 | 807 | spellbook, 22 spells, Wish | everything | `state.rs`, `phases.rs`, new steps |
| 13 | Razzle | Razzle | F1, F2 | 2.6 | 535 | several pieces; only needs F1 and F2, so it can start in the first wave | everything | `state.rs` (`create_game`), `steps.rs` |

Outside the batches: **Rogue** (test, 3 effects, 76 lines; only worth it if someone wants the Venom marker checked) and **Knight** (3 cards with no registered effect).

### 6.1 Foundation in stages (what the architect delivers and what each delivery frees)

| Stage | Groups | Frees | Note |
|---|---|---|---|
| 1 | F1, F2, F7 (all the hooks), F10 | batches 1, 2 and 13 | F1 and F2 serve 28 and 26 heroes: everything starts here. Razzle's dev (batch 13) only needs this. |
| 2 | F3 (tokens), F5 (`DELAYED_TRIGGER`, `finishing_steps`), F9 | batches 3, 4 and 12 | F3 is the largest piece (11 heroes) and the only one that touches the end of the round and token creation. Gydion (batch 12) only needs F1, F2, F3, F7 and F9. |
| 3 | F4 (nested action), F6 (cards), F8 (markers), F11 (paired displacement) | batches 5 to 11 | F4 is the most delicate (abort and nested action context in `engine.rs`); F11 is small (Hanu and Widget). |

Notes for the execution order with 5 devs:

- **Razzle, Gydion and NebKher are the critical path** (size 2.6 to 3.6, but each one touches the engine, not just effects). The order by ease puts them last, but the foundation staggers them: Razzle only needs stage 1 (starts with batches 1 and 2), Gydion stage 2 (starts with batches 3 and 4) and NebKher stage 3. With 5 devs, a reasonable sequence is: stage 1 → batches 13, 1, 2; stage 2 → 12, 3, 4; stage 3 → 5 to 11 as the devs free up.
- Batches 1 and 2 (7 heroes) have the least risk and the most gain: they prove F1, F2, F7 and F10 in a game before the big ones depend on them.
- **File conflicts:** almost every new hero creates `src/effects/<hero>.rs` and adds a line in `src/effects/mod.rs` (trivial conflict). The batches that touch the same engine file are 10 and 11 (`phases.rs`), 12 and 13 (`state.rs`), 5 and 7 (`combat.rs`), 6 and 8 (`end_phase.rs`, `state.rs`): it is better not to run these pairs together, or to agree on who goes first.
- **Cordelia** (playtest) is in batch 2 because she exercises F7 and F10; if the playable pool is the priority, she can be left for the end without blocking anyone.

## 7. Sheet per hero

Each sheet: what the hero asks for that Rust does not have. 'Only his' are steps and filters that no other hero to port uses (with Python lines); 'shared' come from the foundation (F group in brackets). `--hero` prints the same thing with the arguments and the per-card list.

### Bain

- **pool**, 2 star(s), 18 effects in `scripts/bain_effects.py` (835 lines, 560 of code); size 2.0; batch 6.
- **Ultimate:** A Complicated Profession (`a_complicated_profession`): After you give a hero the :bounty_marker: Bounty marker, that hero discards a card, if able.
- **Only his:** `GuessCardColorStep` (107), `RemoveMarkerStep` (32), `RevealAndResolveGuessStep` (86), `ValidateRepeatStep` (32), `HasMarkerFilter` (16)
- **Shared:** `ComputeHexStep` [F1], `PlaceMarkerStep` [F8], `CardsInContainerFilter` [F2], `ClearLineOfSightFilter` [F2]
- **Effects, tokens, markers:** no query in Rust: `DELAYED_TRIGGER`; markers: `BOUNTY`.
- **Hooks and passives:** passives `after_place_marker`.
- **Own mechanics (2):** Bounty marker: singleton in `state.markers`, worth 1 extra life on defeat (`steps/combat.py:599`), goes into the hero's stats and leaves with the end of the round; `after_place_marker` trigger (ultimate); guess the color of an enemy's card (`state.card_guess`/`card_reveal`, the player's view hides the hand); `DELAYED_TRIGGER` with `finishing_steps`.
- **Recorded games:** `tests/fixtures/traces/bain-brogan.jsonl.gz` (106 KB). Seed 1: 9 of 1501 decisions, stops at effect light_crossbow: build_steps; seed 2: 2 of 920 decisions, stops at effect a_game_of_chance: build_steps

### Brynn

- **pool**, 3 star(s), 17 effects in `scripts/brynn_effects.py` (703 lines, 544 of code); size 1.3; batch 1.
- **Ultimate:** Over the Top (`over_the_top`): While you are performing actions, all enemy heroes in play count as being adjacent to 3 or more obstacles.
- **Only his:** `AdjacentToObstaclesFilter` (57)
- **Shared:** `CheckUnitFiltersStep` [F1], `CountStep` [F1], `AndFilter` [F2]
- **Own mechanics (1):** Almost nothing for the engine: the `over_the_top` ultimate changes `AdjacentToObstaclesFilter` from the inside (`filters_hex.py:340`: enemies count as surrounded while she acts). Card selection by action type (`card_action_types`).
- **Recorded games:** `tests/fixtures/traces/brynn-brogan.jsonl.gz` (131 KB). Seed 1: 4 of 1882 decisions, stops at effect brynn_high_ground: build_steps; seed 2: 5 of 1186 decisions, stops at effect bear_trap: build_steps

### Cordelia

- **playtest**, 2 star(s), 18 effects in `scripts/cordelia_effects.py` (771 lines, 655 of code); size 2.2; batch 2.
- **Ultimate:** Witching Hour (`witching_hour`): Enemy heroes in radius cannot perform attack actions if their Attack value is below zero.
- **Only his:** `LoseCoinsStep` (41), `RevealHandCardStep` (68)
- **Shared:** `CollectUnitsStep` [F1], `ForEachStep` [F1], `AdjacencyFilter` [F2], `CardsInContainerFilter` [F2]
- **Effects, tokens, markers:** types that Rust queries and stops at: `BASIC_ACTION_STAT_BONUS`; query ready, creation unchecked: `AREA_STAT_MODIFIER`.
- **Hooks and passives:** hooks `should_offer_passive`, `get_action_prevention_reason`; passives `after_card_discard`.
- **Own mechanics (3):** Playtest hero. `BASIC_ACTION_STAT_BONUS` (needs `performing_card`; today `rules.rs` stops), global `AREA_STAT_MODIFIER`, passive granted by an effect (`granted_passive_effect_id`; Rust's `OfferPassive` does not have it), ultimate `get_action_prevention_reason` (forbids an attack with Attack < 0), reveal a card from the hand (`state.card_reveal`), lose coins.
- **Recorded games:** `tests/fixtures/traces/cordelia-brogan.jsonl.gz` (69 KB). Seed 1: 4 of 507 decisions, stops at effect broom_for_improvement: build_steps; seed 2: 2 of 1095 decisions, stops at effect bewitch: build_steps

### Cutter

- **pool**, 3 star(s), 18 effects in `scripts/cutter_effects.py` (744 lines, 506 of code); size 1.4; batch 5.
- **Ultimate:** Legend of the Skies (`legend_of_the_skies`): The first time each turn after you perform a primary action, you may perform the primary action of a card in the previous turn slot.
- **Only his:** `CheckSoloWinStep` (36), `CheckZoneChangeStep` (33), `MoveTowardTargetStep` (62)
- **Shared:** `ComputeHexStep` [F1], `PerformPrimaryActionStep` [F4], `ClearLineOfSightFilter` [F2], `CountMatchFilter` [F2], `SameDirectionFromOriginFilter` [F2]
- **Hooks and passives:** hooks `should_offer_passive`; passives `after_primary_action`.
- **Own mechanics (1):** Individual victory with 13 coins (`CheckSoloWinStep` records `individual_winner_id`/`victory_condition`); the ultimate repeats the primary action of the card in the previous slot (`PerformPrimaryActionStep`, group F4); `MoveTowardTargetStep`, `CheckZoneChangeStep`, clear line of sight. `charge_anchor_filter` already exists in Rust (`ChargeAnchor`).
- **Recorded games:** `tests/fixtures/traces/cutter-brogan.jsonl.gz` (99 KB). Seed 1: 4 of 1035 decisions, stops at effect brace_for_impact: build_steps; seed 2: 2 of 1259 decisions, stops at effect bombardment: build_steps

### Dodger

- **pool**, 1 star(s), 18 effects in `scripts/dodger_effects.py` (954 lines, 603 of code); size 1.9; batch 4.
- **Ultimate:** Tide of Darkness (`tide_of_darkness`): While you are performing an action, all spaces count as if they were in the battle zone and had a friendly minion spawn point.
- **Only his:** `GainItemStep` (32)
- **Shared:** `ForEachStep` [F1], `MultiSelectStep` [F1], `RespawnMinionAtHexStep` [F9], `BattleZoneFilter` [F9], `CardsInContainerFilter` [F2], `SpawnPointTeamFilter` [F9]
- **Effects, tokens, markers:** types that Rust queries and stops at: `REPEAT_PREVENTION`; query ready, creation unchecked: `AREA_STAT_MODIFIER`.
- **Own mechanics (3):** The `tide_of_darkness` ultimate touches the engine: `filters_hex.py:562,603,633` call `dodger_effects._actor_has_tide_of_darkness` (every hex counts as a battle zone and a friendly spawn point for whoever acts). `REPEAT_PREVENTION` (today `card_steps.rs` stops), `GainItemStep` (Attack item), `AREA_STAT_MODIFIER`, respawn a minion on a chosen hex.
- **Recorded games:** `tests/fixtures/traces/dodger-brogan.jsonl.gz` (184 KB). Seed 1: 4 of 3066 decisions, stops at effect death_trap: build_steps; seed 2: 5 of 1579 decisions, stops at effect dark_ritual: build_steps

### Emmitt

- **pool**, 4 star(s), 18 effects in `scripts/emmitt_effects.py` (828 lines, 584 of code); size 2.0; batch 10.
- **Ultimate:** Alternative Timelines (`alternative_timelines`): You may play two cards each turn; if you do, after the cards are revealed, retrieve one of your unresolved cards.
- **Only his:** `ResolveTurnStartHexStep` (38), `HasResolvedCardFilter` (21), `HasTurnStartPositionFilter` (14), `RemainedInPlaceFilter` (22)
- **Shared:** `CollectUnitsStep` [F1], `ForEachStep` [F1], `PlaceTokenBatchStep` [F3], `RemoveTokenStep` [F3], `SwapCardStep` [F6], `CardsInContainerFilter` [F2], `HasStraightLineDestinationFilter` [F2], `HasUnresolvedCardFilter` [F2], `TokenTypeFilter` [F3]
- **Effects, tokens, markers:** types that Rust queries and stops at: `REVERSED_INITIATIVE`; no query in Rust: `DELAYED_TRIGGER`; query ready, creation unchecked: `IMMUNITY_ENEMY_ACTIONS`; tokens: `GLITCH`.
- **Hooks and passives:** **plays two cards**.
- **Own mechanics (3):** The ultimate plays two cards per turn (`pending_second_cards`, `planning_done`, `extra_turn_card`, order choice; `phases.rs` stops at 2 points). `REVERSED_INITIATIVE` (`phases.rs` stops), `DELAYED_TRIGGER`, `IMMUNITY_ENEMY_ACTIONS`, Glitch tokens in a batch with a swap, position at the start of the turn (`ResolveTurnStartHexStep`; Rust already keeps `last_turn_positions`), swap resolved cards, `state.turn_discard_log` (retrieve what was discarded in the turn), `defense_uses_initiative` (the field already exists in `AttackSequence`).
- **Recorded games:** `tests/fixtures/traces/emmitt-brogan.jsonl.gz` (121 KB). Seed 1: 4 of 1331 decisions, stops at effect temporal_punch: build_steps; seed 2: 2 of 1485 decisions, stops at effect reverse_time: build_steps

### Garrus

- **pool**, 2 star(s), 18 effects in `scripts/garrus_effects.py` (665 lines, 498 of code); size 0.9; batch 5.
- **Ultimate:** Battle Fury (`battle_fury`): Each time after one of your resolved cards is discarded, you may perform its primary action.
- **Only his:** no exclusive new piece.
- **Shared:** `CountStep` [F1], `MayRepeatNTimesStep` [F1], `PerformPrimaryActionStep` [F4], `RelativeDistanceFilter` [F2]
- **Hooks and passives:** hooks `should_offer_passive`; passives `after_card_discard`.
- **Own mechanics (0):** Only shared pieces: the `battle_fury` ultimate performs the primary action of a resolved card that was discarded (`after_card_discard` + `should_offer_passive` + `PerformPrimaryActionStep`), `MayRepeatNTimesStep`, PLAYED container.
- **Recorded games:** `tests/fixtures/traces/garrus-brogan.jsonl.gz` (146 KB). Seed 1: 2 of 1631 decisions, stops at effect chilling_howl: build_steps; seed 2: 2 of 1768 decisions, stops at effect angry_strike: build_steps

### Gydion

- **pool**, 4 star(s), 24 effects in `scripts/gydion_effects.py` (883 lines, 807 of code); size 3.2; batch 12.
- **Ultimate:** The Archwizard (`the_archwizard`): Whenever you would add cards to the spellbook, you may cast the "Wish" spell in the spellbook instead.
- **Only his:** `CastSpellStep` (98), `PrepareSpellbookStep` (36), `RemovePreparedSpellsStep` (80), `RestoreSpentLifeCounterStep` (47), `WishSequenceStep` (69), `CanBePlacedByActorFilter` (21)
- **Shared:** `CheckUnitFiltersStep` [F1], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `RespawnMinionAtHexStep` [F9], `AndFilter` [F2], `BattleZoneFilter` [F9], `CardsInContainerFilter` [F2], `CountMatchFilter` [F2], `MinionTypesFilter` [F9], `SpawnPointTeamFilter` [F9]
- **Effects, tokens, markers:** tokens: `FAMILIAR`.
- **Hooks and passives:** hooks `should_offer_passive`; passives `before_prepare_spellbook`.
- **Own mechanics (4):** Spellbook: 22 spells (`SPELLBOOK`/`OUTSIDE_SPELLBOOK`, `PrepareSpellbookStep`, `CastSpellStep`, `RemovePreparedSpellsStep`); `Wish` (3 uses = team victory, `wish_cast_count`); ultimate with `before_prepare_spellbook`; Familiar token; `RestoreSpentLifeCounterStep`; the spells create effects (immunity to basic/non-basic attacks). 2 card effects + 22 spell effects in the same file.
- **Recorded games:** `tests/fixtures/traces/gydion-brogan.jsonl.gz` (84 KB). Seed 1: 4 of 643 decisions, stops at effect elementary_abjuration: build_steps; seed 2: 2 of 1210 decisions, stops at effect cantrip: build_steps

### Hanu

- **pool**, 3 star(s), 18 effects in `scripts/hanu_effects.py` (612 lines, 380 of code); size 1.9; batch 10.
- **Ultimate:** The Ultimate Trick (`the_ultimate_trick`): You choose the next action, and how it is performed, for a hero you target with the "Hurry Up!".
- **Only his:** `ScheduleActionControlStep` (59), `ScheduleJourneyReturnStep` (111), `SetCardInitiativeStep` (71)
- **Shared:** `CheckTargetDefeatedStep` [F1], `CoDirectionalDragStep` [F11], `AdjacencyFilter` [F2], `AndFilter` [F2], `CoMoverValidHexFilter` [F11], `HasUnresolvedCardFilter` [F2]
- **Effects, tokens, markers:** types that Rust queries and stops at: `CONTROL_NEXT_ACTION`; no query in Rust: `DELAYED_TRIGGER`; query ready, creation unchecked: `IMMUNITY_ENEMY_ACTIONS`.
- **Own mechanics (3):** `CONTROL_NEXT_ACTION` (ultimate: Hanu chooses another hero's action; `engine.rs` stops, and in Python the `session` remaps the answers, `context['controlled_hero_id']`); `SetCardInitiativeStep` (the card's printed initiative: `initiative_override`, outside `CardInst` today); round trip (`ScheduleJourneyReturnStep`: `DELAYED_TRIGGER` + `IMMUNITY_ENEMY_ACTIONS`, swap at the end of the turn).
- **Recorded games:** `tests/fixtures/traces/hanu-brogan.jsonl.gz` (141 KB). Seed 1: 4 of 1824 decisions, stops at effect helping_hand: build_steps; seed 2: 2 of 1601 decisions, stops at effect fight_and_flight: build_steps

### Ignatia

- **pool**, 4 star(s), 17 effects in `scripts/ignatia_effects.py` (949 lines, 693 of code); size 1.6; batch 3.
- **Ultimate:** Chaos Incarnate (`chaos_incarnate`): The first time each turn after you perform a primary action, you may flip the Tie Breaker coin; if you do, you may perform that action again, choosing different targets.
- **Only his:** `PlaceTokenTrailStep` (75)
- **Shared:** `CountStep` [F1], `PlaceTokenStep` [F3], `AndFilter` [F2], `CountMatchFilter` [F2], `HasStraightLineDestinationFilter` [F2], `NotInStraightLineFilter` [F2], `TokenTypeFilter` [F3]
- **Effects, tokens, markers:** no query in Rust: `EQUILIBRIUM`; tokens: `MAGMA`.
- **Own mechanics (1):** `EQUILIBRIUM` (choose the side of the tie-breaker coin; the query stays inside the script), the `chaos_incarnate` ultimate flips the coin in the middle of the turn (`FlipTieBreakerCoinStep`, which Rust already has; the ultimate has no effect class, the script recognizes it by the id), text per side of the coin, `PlaceTokenTrailStep` (Magma trail), `MoveUnitStep` with `success_output_key`/`crossed_obstacles_output_key`, `CountMatchFilter(include_tokens)`.
- **Recorded games:** `tests/fixtures/traces/ignatia-brogan.jsonl.gz` (142 KB). Seed 1: 2 of 1466 decisions, stops at effect chaos_bolt: build_steps; seed 2: 2 of 1643 decisions, stops at effect abrupt_combustion: build_steps

### Min

- **pool**, 2 star(s), 18 effects in `scripts/min_effects.py` (924 lines, 699 of code); size 2.6; batch 9.
- **Ultimate:** Flurry of Blows (`flurry_of_blows`): Each time after you perform an attack action, you may repeat it once on a different target.
- **Only his:** `ApplyAfterAttackCardTextStep` (73), `ConvertCardToItemStep` (52)
- **Shared:** `CountStep` [F1], `ForEachStep` [F1], `MultiSelectStep` [F1], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `TokenTypeFilter` [F3]
- **Effects, tokens, markers:** types that Rust queries and stops at: `LOS_BLOCKER`; no query in Rust: `DELAYED_TRIGGER`; query ready, creation unchecked: `DOUBLE_ITEMS`; tokens: `GRENADE`, `MINE_BLAST`, `MINE_DUD`, `SMOKE_BOMB`.
- **Hooks and passives:** hooks `should_offer_passive`; passives `after_attack`.
- **Own mechanics (4):** Smoke Bomb and Grenade tokens (it explodes at the end of the turn, `DELAYED_TRIGGER`); mines (`MINE_BLAST`/`MINE_DUD`, flipped, passable; `TriggerMineStep`/`MinePathChoiceStep` in movement; today `steps.rs` and `card_steps.rs` stop); `LOS_BLOCKER` (`steps.rs` stops); `DOUBLE_ITEMS` (query ready); `ConvertCardToItemStep` (a card becomes an item, `RETIRED` state); `ApplyAfterAttackCardTextStep`; the ultimate repeats the attack (`after_attack`).
- **Recorded games:** `tests/fixtures/traces/min-brogan.jsonl.gz` (138 KB). Seed 1: 2 of 1058 decisions, stops at effect fast_as_lightning: build_steps; seed 2: 2 of 2060 decisions, stops at effect crane_stance: build_steps

### Misa

- **pool**, 2 star(s), 18 effects in `scripts/misa_effects.py` (723 lines, 511 of code); size 1.2; batch 1.
- **Ultimate:** Power Overwhelming (`power_overwhelming`): Whenever you choose one, you may choose two different options instead, in any order. Each time after you place yourself, an enemy hero adjacent to you discards a card, if able.
- **Only his:** no exclusive new piece.
- **Shared:** `CheckDistanceStep` [F1], `BetweenHexesFilter` [F2], `CountMatchFilter` [F2], `RelativeDistanceFilter` [F2]
- **Effects, tokens, markers:** types that Rust queries and stops at: `PRE_ACTION_MOVEMENT`; query ready, creation unchecked: `AREA_STAT_MODIFIER`.
- **Own mechanics (1):** `PRE_ACTION_MOVEMENT` (`steps.rs` stops), `AREA_STAT_MODIFIER` (creation), 'choose two options' ultimate (inside the scripts), `BetweenHexesFilter`, `CheckDistanceStep`.
- **Recorded games:** `tests/fixtures/traces/misa-brogan.jsonl.gz` (91 KB). Seed 1: 4 of 699 decisions, stops at effect focus: build_steps; seed 2: 2 of 1395 decisions, stops at effect challenge_accepted: build_steps

### Mortimer

- **pool**, 3 star(s), 18 effects in `scripts/mortimer_effects.py` (1091 lines, 958 of code); size 1.7; batch 3.
- **Ultimate:** Master of Puppets (`master_of_puppets`): Whenever you would choose up to three times, you may choose up to five times instead.
- **Only his:** no exclusive new piece.
- **Shared:** `AddContextValueStep` [F1], `CountStep` [F1], `MoveTokenStep` [F3], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `AndFilter` [F2], `CountMatchFilter` [F2], `TokenTypeFilter` [F3]
- **Effects, tokens, markers:** tokens: `ZOMBIE`.
- **Own mechanics (0):** Only Zombie tokens (some persist at the end of the round), `MoveTokenStep` (the token pushes), swap a minion for a token, `AddContextValueStep`; 'up to 5 times' ultimate inside the scripts. Depends on group F3.
- **Recorded games:** `tests/fixtures/traces/mortimer-brogan.jsonl.gz` (176 KB). Seed 1: 4 of 2112 decisions, stops at effect corpse_slam: build_steps; seed 2: 2 of 2057 decisions, stops at effect awaken: build_steps

### Mrak

- **pool**, 3 star(s), 17 effects in `scripts/mrak_effects.py` (524 lines, 402 of code); size 1.8; batch 7.
- **Ultimate:** Rock and a Hard Place (`rock_and_a_hard_place`): Once per turn, after you place one or more :rock_token: Rock tokens into one or more spaces adjacent to one or more enemy heroes, each of those heroes discards a card, if able.
- **Only his:** `OfferRockUltimateStep` (103), `PlaceTokensInLineStep` (84), `FarthestEmptyAdjacentFilter` (62), `MaxEmptySpacesInLineFilter` (51)
- **Shared:** `PlaceTokenBatchStep` [F3], `PlaceTokenStep` [F3], `AdjacentToTerrainFilter` [F2], `CountMatchFilter` [F2], `SameDirectionFromOriginFilter` [F2], `TokenTypeFilter` [F3]
- **Effects, tokens, markers:** types that Rust queries and stops at: `DISCARD_SHIELD`; tokens: `ROCK`.
- **Own mechanics (2):** `DISCARD_SHIELD` (shield cards; `card_steps.rs` and `combat.rs` stop), Rock tokens, `OfferRockUltimateStep` (the `rock_and_a_hard_place` ultimate, level 8, offers a rock after placing rocks, `markers.py:683`), `PlaceTokensInLineStep`, `PlaceTokenBatchStep`, line filters.
- **Recorded games:** `tests/fixtures/traces/mrak-brogan.jsonl.gz` (152 KB). Seed 1: 2 of 1210 decisions, stops at effect fissure: build_steps; seed 2: 2 of 2594 decisions, stops at effect boulder_rush: build_steps

### NebKher

- **pool**, 4 star(s), 18 effects in `scripts/nebkher_effects.py` (884 lines, 723 of code); size 3.6; batch 11.
- **Ultimate:** What the Hell Are You? (`what_the_hell_are_you`): Each time after you laugh diabolically as part of performing an action, all enemy heroes in radius discard a card, or are defeated.
- **Only his:** `LaughStep` (36), `PerformCardActionStep` (226), `SwapResolvedCardsStep` (77), `AdjacentToTokenFilter` (51), `HasPreviousSlotCardFilter` (17)
- **Shared:** `ChooseCardColorStep` [F6], `CollectUnitsStep` [F1], `ForEachStep` [F1], `ForceDiscardByColorStep` [F6], `PlaceTokenStep` [F3], `CardsInContainerFilter` [F2], `CountMatchFilter` [F2], `TokenTypeFilter` [F3]
- **Effects, tokens, markers:** types that Rust queries and stops at: `AFTER_CARDS_PLAYED_TRIGGER`, `TOPOLOGY_ISOLATION`, `TOPOLOGY_SPLIT`; no query in Rust: `ILLUSION_MINION_EQUIVALENCE`; tokens: `ILLUSION`.
- **Hooks and passives:** passives `after_laugh`.
- **Own mechanics (6):** Illusions (Illusion token + `ILLUSION_MINION_EQUIVALENCE`: counts as a minion; Rust stops in `filters.rs`, `steps.rs`, `combat.rs`); topology (`TOPOLOGY_SPLIT`/`ISOLATION`, the board splits; 9 `not_ported` points in Rust); `AFTER_CARDS_PLAYED_TRIGGER` (`phases.rs` stops); `PerformCardActionStep` (performs the card in an enemy's previous slot, swapping tokens for illusions and skipping markers); `LaughStep` + `after_laugh`; swap resolved cards; name a color.
- **Recorded games:** `tests/fixtures/traces/nebkher-brogan.jsonl.gz` (142 KB). Seed 1: 4 of 1422 decisions, stops at effect fleeting_image: build_steps; seed 2: 5 of 1833 decisions, stops at effect diabolical_laughter: build_steps

### Razzle

- **pool**, 4 star(s), 18 effects in `scripts/razzle_effects.py` (614 lines, 535 of code); size 2.6; batch 13.
- **Ultimate:** Twin Strike (`twin_strike`): After you perform a basic attack action, another one of you may repeat it once, targeting a different unit.
- **Only his:** `RazzleMirroredPushStep` (244), `RemoveHeroPieceStep` (79), `SetActingPieceStep` (26), `SpawnHeroPieceStep` (102), `CanRepeatFilter` (7), `HeroPieceFilter` (22)
- **Shared:** `AddContextValueStep` [F1], `CountStep` [F1], `CountMatchFilter` [F2]
- **Own mechanics (3):** Multi-piece hero: `create_game` refuses (`state.rs`: 'multi-piece hero does not exist in Rust yet'), `piece_supply` 4, pieces in `misc_entities`, `acting_piece_id`, shared hand and discard; `SetActingPiece`/`SpawnHeroPiece`/`RemoveHeroPiece`/`RazzleMirroredPush`. Rust has only the stub `ChooseActingPiece`. His fixture is in `tests/fixtures/traces-pendentes/`.
- **Recorded games:** `tests/fixtures/traces-pendentes/razzle-brogan.jsonl.gz` (118 KB). Rust does not even create the game (see section 8).

### Rogue

- **test**, no star(s), 3 effects in `scripts/rogue_effects.py` (108 lines, 76 of code); size 0.4; outside the batches.
- **Only his:** no exclusive new piece.
- **Shared:** `PlaceMarkerStep` [F8], `SwapCardStep` [F6]
- **Effects, tokens, markers:** markers: `VENOM`.
- **Hooks and passives:** hooks `get_steps` ×3.
- **Own mechanics (1):** Test hero (5 cards, 3 effects, 108 lines): `get_steps` overridden, Venom marker, `PlaceMarkerStep`, `SwapCardStep`.

### Rowenna

- **pool**, 2 star(s), 18 effects in `scripts/rowenna_effects.py` (1073 lines, 765 of code); size 1.6; batch 1.
- **Ultimate:** Fabled Lance (`fabled_lance`): All your attack actions gain the "Ranged" subtype, target a unit in range, and count as having a printed Range value of 2.
- **Only his:** no exclusive new piece.
- **Shared:** `CheckUnitTypeStep` [F1], `CountStep` [F1], `AdjacencyFilter` [F2], `CardsInContainerFilter` [F2]
- **Own mechanics (1):** Almost nothing for the engine: the `fabled_lance` ultimate (attacks become ranged with a printed range of 2) through the stat query (`engine.stats.get_computed_stat`); `DefeatUnitStep(assist_multiplier)`.
- **Recorded games:** `tests/fixtures/traces/rowenna-brogan.jsonl.gz` (117 KB). Seed 1: 2 of 1540 decisions, stops at effect code_of_chivalry: build_steps; seed 2: 11 of 1262 decisions, stops at effect code_of_chivalry: build_steps

### Sabina

- **pool**, 1 star(s), 18 effects in `scripts/sabina_effects.py` (841 lines, 552 of code); size 1.0; batch 2.
- **Ultimate:** Big Sodding Gun (`big_sodding_gun`): Your basic attack has +2 :range: Range and +2 :attack: Attack. If you push an enemy hero, that hero discards a card, or is defeated.
- **Only his:** no exclusive new piece.
- **Shared:** `CountStep` [F1], `ForEachStep` [F1], `MayRepeatNTimesStep` [F1], `MultiSelectStep` [F1], `AdjacencyFilter` [F2]
- **Hooks and passives:** hooks `get_stat_auras`; passives `after_push`.
- **Own mechanics (0):** The `big_sodding_gun` ultimate: `get_stat_auras` (+2 range and +2 attack on the basic attack) and the `after_push` passive (Rust already fires `after_push`); `PushUnitStep(collision_output_key)`. Depends on the F7 hook.
- **Recorded games:** `tests/fixtures/traces/sabina-brogan.jsonl.gz` (87 KB). Seed 1: 4 of 885 decisions, stops at effect listen_up: build_steps; seed 2: 2 of 1052 decisions, stops at effect back_to_back: build_steps

### Silverarrow

- **pool**, 2 star(s), 18 effects in `scripts/silverarrow_effects.py` (740 lines, 520 of code); size 1.3; batch 5.
- **Ultimate:** Wild Hunt (`wild_hunt`): Each time before you perform an action, you may move 2 spaces in a straight line.
- **Only his:** `ComputeDistanceStep` (55)
- **Shared:** `CheckUnitTypeStep` [F1], `CountMatchFilter` [F2]
- **Effects, tokens, markers:** types that Rust queries and stops at: `MOVEMENT_AURA_ZONE`; no query in Rust: `DELAYED_TRIGGER`.
- **Hooks and passives:** passives `before_action`.
- **Own mechanics (1):** `MOVEMENT_AURA_ZONE` (Trailblazer; `steps.rs` stops), `DELAYED_TRIGGER`, `ComputeDistanceStep`, `FastTravel` with `require_zone_change` (Rust already has it), `before_action` ultimate (moves 2 in a straight line).
- **Recorded games:** `tests/fixtures/traces/silverarrow-brogan.jsonl.gz` (146 KB). Seed 1: 4 of 1444 decisions, stops at effect grasping_roots: build_steps; seed 2: 5 of 1784 decisions, stops at effect disorient: build_steps

### Snorri

- **pool**, 4 star(s), 18 effects in `scripts/snorri_effects.py` (904 lines, 765 of code); size 2.7; batch 8.
- **Ultimate:** Rune Mastery (`rune_mastery`): Each time you perform an action, choose one inactive rune; that rune counts as a second active rune for this action.
- **Only his:** `ChooseRuneStep` (64), `PlaceRunesStep` (71), `SnapshotAdjacentHeroesStep` (48), `SwapItemCardStep` (76), `ContextIdsFilter` (9)
- **Shared:** `CheckUnitTypeStep` [F1], `CountStep` [F1], `ForceDiscardByColorStep` [F6], `SwapCardStep` [F6], `AndFilter` [F2]
- **Effects, tokens, markers:** query ready, creation unchecked: `IMMUNITY_ENEMY_ACTIONS`; runes: `ANVIL`, `AXE`, `BIRD`, `HORN`.
- **Hooks and passives:** hooks `build_on_block_steps` ×3, `get_passive_configs`, `should_offer_passive`; passives `before_action`, `before_defense`.
- **Own mechanics (3):** Runes: `hero.rune_slots` (4 markers under the turn slots), `PlaceRunesStep`, `ChooseRuneStep`, 'active rune' queried in the cards; ultimate with two passives (`before_action` and `before_defense`, `get_passive_configs`); `build_on_block_steps` (oaths); `IMMUNITY_ENEMY_ACTIONS`; items (`SwapItemCardStep`, `ITEM` state); swap card, force discard by color, `SnapshotAdjacentHeroesStep`. The key `snorri_ult_rune_defense` is already in Rust's `PER_DEFENSE_KEYS`.
- **Recorded games:** `tests/fixtures/traces/snorri-brogan.jsonl.gz` (105 KB). Seed 1: 17 of 1306 decisions, stops at effect runic_dagger: build_steps; seed 2: 5 of 1218 decisions, stops at effect inscribe_the_runes: build_steps

### Swift

- **pool**, 3 star(s), 18 effects in `scripts/swift_effects.py` (693 lines, 494 of code); size 1.2; batch 5.
- **Ultimate:** Bullet Time (`bullet_time`): After you resolve a basic card, you may perform the primary action on that card; you cannot target the same enemy hero twice in the same turn this way.
- **Only his:** no exclusive new piece.
- **Shared:** `ForEachStep` [F1], `MultiSelectStep` [F1], `PerformPrimaryActionStep` [F4], `AdjacentToTerrainFilter` [F2], `NotInStraightLineFilter` [F2]
- **Effects, tokens, markers:** types that Rust queries and stops at: `MINION_DEFEAT_BOUNTY`; no query in Rust: `DELAYED_TRIGGER`.
- **Hooks and passives:** hooks `should_offer_passive`; passives `after_basic_action`.
- **Own mechanics (1):** `MINION_DEFEAT_BOUNTY` (`combat.rs` stops at 2 points), `DELAYED_TRIGGER`, the `bullet_time` ultimate (`PerformPrimaryActionStep` after a basic card, without repeating the target), `AdjacentToTerrainFilter`, `FastTravelSequence(unit_id)`.
- **Recorded games:** `tests/fixtures/traces/swift-brogan.jsonl.gz` (102 KB). Seed 1: 4 of 1091 decisions, stops at effect reload: build_steps; seed 2: 2 of 1305 decisions, stops at effect bounce: build_steps

### Takahide

- **pool**, 4 star(s), 20 effects in `scripts/takahide_effects.py` (726 lines, 488 of code); size 1.9; batch 6.
- **Ultimate:** Ready for War (`ready_for_war`): Return your silver card to your deck and take two gold cards from your deck into your hand. ( You now have a total hand size of 6 cards. )
- **Only his:** `SwapWithDeckCardStep` (119)
- **Shared:** `ForceDiscardByColorStep` [F6], `SwapCardStep` [F6], `CardsInContainerFilter` [F2], `HasUnresolvedCardFilter` [F2]
- **Effects, tokens, markers:** types that Rust queries and stops at: `EMPTY_HEX_OBSTACLE`.
- **Hooks and passives:** **`on_ultimate_unlocked`**.
- **Own mechanics (3):** `on_ultimate_unlocked` (the ultimate returns the silver and brings 2 golds to the hand, hand of 6; `end_phase.rs` stops), `EMPTY_HEX_OBSTACLE` (`rules.rs` stops), `SwapWithDeckCardStep` (swaps the gold card with the deck; 2 cards (Sting Like a Bee and Strike Like a Tiger) start in the deck and Rust already handles `starts_in_deck`), selection by color/state/`include_facedown`. 20 effects.
- **Recorded games:** `tests/fixtures/traces/takahide-brogan.jsonl.gz` (99 KB). Seed 1: 4 of 963 decisions, stops at effect come_to_aid: build_steps; seed 2: 5 of 1222 decisions, stops at effect bushido: build_steps

### Tali

- **pool**, 3 star(s), 18 effects in `scripts/tali_effects.py` (717 lines, 627 of code); size 1.9; batch 9.
- **Ultimate:** Reign of Winter (`reign_of_winter`): Each time after you defeat a minion with your basic attack, an enemy hero in radius discards a card of the color of your choice, if able.
- **Only his:** `DirectionalMoveUnitsStep` (136)
- **Shared:** `ChooseCardColorStep` [F6], `ForceDiscardByColorStep` [F6], `MayRepeatNTimesStep` [F1], `PerformPrimaryActionStep` [F4], `PlaceTokenStep` [F3], `RecordTargetStep` [F1], `CardsInContainerFilter` [F2]
- **Effects, tokens, markers:** no query in Rust: `DELAYED_TRIGGER`; query ready, creation unchecked: `AREA_STAT_MODIFIER`; tokens: `ICE`, `TOTEM`.
- **Hooks and passives:** hooks `should_offer_passive`; passives `after_attack`.
- **Own mechanics (2):** Ice tokens (-1 initiative per adjacent token: `AREA_STAT_MODIFIER` attached to a token, `is_token_effect`/`origin_id_key`) and Totem (`MINION_PROTECTION` with `sacrifice_origin_token`; `combat.rs` already comments on the case); `DirectionalMoveUnitsStep`; `DELAYED_TRIGGER` (Blizzard repeats at the end of the turn); cards that depend on 'being in the discard'; `PerformPrimaryActionStep`; `ChooseCardColorStep`; `after_attack` ultimate.
- **Recorded games:** `tests/fixtures/traces/tali-brogan.jsonl.gz` (86 KB). Seed 1: 2 of 972 decisions, stops at effect commune_with_spirits: build_steps; seed 2: 2 of 882 decisions, stops at effect cold_snap: build_steps

### Tigerclaw

- **pool**, 1 star(s), 18 effects in `scripts/tigerclaw_effects.py` (1111 lines, 820 of code); size 1.9; batch 6.
- **Ultimate:** Cloak and Daggers (`cloak_and_daggers`): After you perform a basic action, you may repeat it once; if you repeat an attack action, you cannot target the same unit.
- **Only his:** `StealCoinsStep` (50), `SpaceBehindEmptyFilter` (49), `TerrainFilter` (16)
- **Shared:** `ComputeHexStep` [F1], `CountStep` [F1], `PlaceMarkerStep` [F8]
- **Effects, tokens, markers:** markers: `POISON`.
- **Hooks and passives:** hooks `should_offer_passive`, `build_on_block_steps` ×4; passives `after_basic_action`.
- **Own mechanics (1):** Poison marker (-1/-2 in attack, defense and initiative: the 'Markers' item of `rules.rs` is empty), `StealCoinsStep`, `build_on_block_steps` (Evade, Parry, Riposte, Sidestep), the `after_basic_action` ultimate (repeats a basic action without repeating the target), `SpaceBehindEmptyFilter`, `TerrainFilter`.
- **Recorded games:** `tests/fixtures/traces/tigerclaw-brogan.jsonl.gz` (161 KB). Seed 1: 2 of 2170 decisions, stops at effect blink_strike: build_steps; seed 2: 2 of 1592 decisions, stops at effect blend_into_shadows: build_steps

### Trinkets

- **pool**, 3 star(s), 18 effects in `scripts/trinkets_effects.py` (722 lines, 523 of code); size 2.2; batch 7.
- **Ultimate:** Unlimited Firepower (`unlimited_firepower`): Gain +1 :range: Range and +1 :radius: Radius.
- **Only his:** `PlaceTurretStep` (54), `RemoveTurretStep` (32)
- **Shared:** `CheckDistanceStep` [F1], `CheckUnitFiltersStep` [F1], `ForEachStep` [F1], `MayRepeatNTimesStep` [F1], `MultiSelectStep` [F1], `PlaceTokenStep` [F3], `RecordTargetStep` [F1]
- **Effects, tokens, markers:** types that Rust queries and stops at: `PRE_ACTION_DISCARD`; query ready, creation unchecked: `AREA_STAT_MODIFIER`; tokens: `BARRIER`.
- **Hooks and passives:** hooks `get_stat_auras`.
- **Own mechanics (4):** Turret (`Turret` in `misc_entities`, `PlaceTurretStep`/`RemoveTurretStep`: a new entity that counts as an obstacle; Rust's `EntityKind` only has Hero, Minion and Token), Barrier tokens (+1 defense per adjacent token: `AREA_STAT_MODIFIER` + `is_token_effect`), `PRE_ACTION_DISCARD` (`steps.rs` stops), `get_stat_auras` (ultimate +1 range and radius), `CheckDistanceStep`, `RecordTargetStep`.
- **Recorded games:** `tests/fixtures/traces/trinkets-brogan.jsonl.gz` (123 KB). Seed 1: 4 of 1108 decisions, stops at effect early_prototype: build_steps; seed 2: 2 of 1582 decisions, stops at effect disruptor_jolt: build_steps

### Ursafar

- **pool**, 2 star(s), 18 effects in `scripts/ursafar_effects.py` (1182 lines, 640 of code); size 2.1; batch 8.
- **Ultimate:** Unbound Fury (`unbound_fury`): You are always enraged, and all your resolved cards count as active.
- **Only his:** `CheckUnitOnBoardStep` (18), `SpendAdditionalLifeCounterStep` (67)
- **Shared:** `CheckTargetDefeatedStep` [F1], `CheckUnitTypeStep` [F1], `CombineBooleanContextStep` [F1], `ForEachStep` [F1], `MultiSelectStep` [F1], `PerformPrimaryActionStep` [F4], `AdjacencyFilter` [F2]
- **Effects, tokens, markers:** no query in Rust: `ENRAGED`.
- **Hooks and passives:** **`on_ultimate_unlocked`**.
- **Own mechanics (3):** `ENRAGED` (lasts the round; `unbound_fury` ultimate: always enraged and resolved cards count as active, via `on_ultimate_unlocked`, `end_phase.rs` stops); card state `is_active_base`/`enraged_active_override` (outside `CardInst` today; Python's snapshot flags these points as 'effect state' and the stretch is skipped); `SpendAdditionalLifeCounterStep`; `CheckTargetDefeatedStep`, `CheckUnitOnBoardStep`; card selection `card_is_active`.
- **Recorded games:** `tests/fixtures/traces/ursafar-brogan.jsonl.gz` (160 KB). Seed 1: 2 of 2553 decisions, stops at effect claws_that_catch: build_steps; seed 2: 2 of 1103 decisions, stops at effect angry_roar: build_steps

### Wasp

- **pool**, 1 star(s), 18 effects in `scripts/wasp_effects.py` (898 lines, 624 of code); size 1.4; batch 2.
- **Ultimate:** High Voltage (`high_voltage`): Each time after you perform a basic skill, you may defeat an enemy minion in radius; an enemy hero who was adjacent to that minion discards a card, if able.
- **Only his:** no exclusive new piece.
- **Shared:** `CheckUnitTypeStep` [F1], `CombineBooleanContextStep` [F1], `ForEachStep` [F1], `MayRepeatNTimesStep` [F1], `MultiSelectStep` [F1], `NotInStraightLineFilter` [F2], `RelativeDistanceFilter` [F2]
- **Effects, tokens, markers:** types that Rust queries and stops at: `STATIC_BARRIER`.
- **Hooks and passives:** hooks `build_on_block_steps` ×2; passives `after_basic_skill`.
- **Own mechanics (1):** `STATIC_BARRIER` (`rules.rs` stops; barrier by radius), `PLACEMENT_PREVENTION` blocking SWAP/PLACE (already exists), `build_on_block_steps` (Deflect/Reflect Projectiles), the `after_basic_skill` ultimate, `CombineBooleanContextStep`, `PushUnitStep(collision_output_key)`.
- **Recorded games:** `tests/fixtures/traces/wasp-brogan.jsonl.gz` (123 KB). Seed 1: 2 of 931 decisions, stops at effect magnetic_dagger: build_steps; seed 2: 2 of 2056 decisions, stops at effect lift_up: build_steps

### Whisper

- **pool**, 2 star(s), 18 effects in `scripts/whisper_effects.py` (1418 lines, 680 of code); size 1.8; batch 4.
- **Ultimate:** Grim Reaper (`grim_reaper`): When performing basic actions, you may choose one, or both.
- **Only his:** `ForceDefenseCardMovementStep` (180), `UnitOnSpawnPointFilter` (17)
- **Shared:** `CountStep` [F1], `ForEachStep` [F1], `MultiSelectStep` [F1], `AndFilter` [F2], `BattleZoneFilter` [F9], `CardsInContainerFilter` [F2]
- **Effects, tokens, markers:** query ready, creation unchecked: `IMMUNITY_ENEMY_ACTIONS`.
- **Own mechanics (1):** `IMMUNITY_ENEMY_ACTIONS` (creation), `UnitOnSpawnPointFilter`, `BattleZoneFilter`, `AdjacentSpawnPointFilter(minion_only/battle_zone_only)`, `ForceDefenseCardMovementStep` (the defender moves with the defense card), 'both options' ultimate inside the scripts. It is the largest file (1,418 lines).
- **Recorded games:** `tests/fixtures/traces/whisper-brogan.jsonl.gz` (177 KB). Seed 1: 2 of 3087 decisions, stops at effect death_seeker: build_steps; seed 2: 2 of 1406 decisions, stops at effect crimson_trail: build_steps

### Widget

- **pool**, 3 star(s), 18 effects in `scripts/widget_effects.py` (667 lines, 572 of code); size 1.0; batch 7.
- **Ultimate:** Dragon Knight (`dragon_knight`): Each time after you perform a movement action, you may perform the primary action on one of your faceup skill cards.
- **Only his:** no exclusive new piece.
- **Shared:** `CoDirectionalDragStep` [F11], `MoveTokenStep` [F3], `PerformPrimaryActionStep` [F4], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `CoMoverValidHexFilter` [F11], `TokenTypeFilter` [F3]
- **Effects, tokens, markers:** tokens: `PYRO`.
- **Hooks and passives:** hooks `should_offer_passive`; passives `after_movement`.
- **Own mechanics (0):** Pyro token (single; moves, swaps, some cards make it persist), `MoveTokenStep`, `CoDirectionalDragStep` + `CoMoverValidHexFilter` (with Hanu), `PerformPrimaryActionStep` (`after_movement` ultimate and Fight As One).
- **Recorded games:** `tests/fixtures/traces/widget-brogan.jsonl.gz` (99 KB). Seed 1: 4 of 1043 decisions, stops at effect diversionary_strike: build_steps; seed 2: 2 of 1262 decisions, stops at effect all_aboard: build_steps

### Wuk

- **pool**, 3 star(s), 18 effects in `scripts/wuk_effects.py` (805 lines, 647 of code); size 1.4; batch 3.
- **Ultimate:** March of Nature (`march_of_nature`): Each time after you resolve a card, you may place a :tree_token: Tree token in radius.
- **Only his:** no exclusive new piece.
- **Shared:** `CollectUnitsStep` [F1], `ForEachStep` [F1], `MayRepeatNTimesStep` [F1], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `BetweenHexesFilter` [F2], `CardsInContainerFilter` [F2], `CountMatchFilter` [F2], `TokenTypeFilter` [F3]
- **Effects, tokens, markers:** types that Rust queries and stops at: `MINION_BATTLE_EXCLUSION`; tokens: `TREE`.
- **Hooks and passives:** passives `after_resolve_card`.
- **Own mechanics (1):** Tree tokens (some persist), `MINION_BATTLE_EXCLUSION` (`end_phase.rs` stops), the `after_resolve_card` passive (Rust already fires it), `BetweenHexesFilter` (Trample/Angry Stampede), `PASSIVE` duration.
- **Recorded games:** `tests/fixtures/traces/wuk-brogan.jsonl.gz` (166 KB). Seed 1: 4 of 1318 decisions, stops at effect mystic_saplings: build_steps; seed 2: 2 of 2745 decisions, stops at effect gifts_of_nature: build_steps

### Xargatha

- **pool**, 1 star(s), 18 effects in `scripts/xargatha_effects.py` (731 lines, 585 of code); size 1.4; batch 4.
- **Ultimate:** Metamorphosis (`metamorphosis`): Gain +1 :movement: Movement and +1 :initiative: Initiative for each enemy unit adjacent to you. You may move through obstacles.
- **Only his:** `CountAdjacentEnemiesStep` (49)
- **Shared:** `CountStep` [F1], `MinionTypesFilter` [F9]
- **Effects, tokens, markers:** no query in Rust: `DELAYED_TRIGGER`, `PETRIFY`.
- **Hooks and passives:** hooks `get_stat_auras`, `get_movement_aura`.
- **Own mechanics (1):** `PETRIFY` (enemy heroes count as a hero and terrain and do not move; `validation_terrain.py:224`; Rust does not query it), `DELAYED_TRIGGER` (end of the round: defeats a minion before the battle), `get_stat_auras` + `get_movement_aura` (Metamorphosis ultimate; `steps.rs` stops), `MinionTypesFilter`, `CountAdjacentEnemiesStep`, `AttackSequenceStep(range_bonus_key)`.
- **Recorded games:** `tests/fixtures/traces/xargatha-brogan.jsonl.gz` (113 KB). Seed 1: 2 of 666 decisions, stops at effect cleave: build_steps; seed 2: 11 of 1833 decisions, stops at effect cleave: build_steps

## 8. Recorded games (Task 2)

Each pool hero not yet ported played 2 games against Brogan (seeds 1 and 2, LONG, `forgotten_island`), recorded with `tools/conferencia/trace_games.py` and compressed with `gzip -9`. Command:

```
REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python \
    tools/conferencia/trace_games.py --red <Hero> --blue Brogan --seeds 1-2 \
    --map forgotten_island --game-type LONG --out /tmp/<hero>-brogan.jsonl
gzip -9 /tmp/<hero>-brogan.jsonl   # then move to tests/fixtures/traces/
```

- **The test passes:** `cargo test --release --test trace` gives 2 of 2 with the new fixtures (`initial_state_matches_the_reference` and `games_follow_the_reference`).
- **Result:** 31 heroes (the 30 of the pool to port plus Cordelia), 62 games, all ended in `game_over` in Python; no hero failed or needed another map or another mode. Size: **4.0 MB** compressed (average 126 KB per hero; from 69 KB to 184 KB), below the cap of ~10 MB, so both seeds stayed.
- **Razzle:** Rust's `create_game` refuses the hero ('multi-piece hero does not exist in Rust yet'), which would bring down both tests in `tests/trace.rs`. The fixture stayed in `tests/fixtures/traces-pendentes/razzle-brogan.jsonl.gz`, which the test does not read. When Rust creates Razzle's game, her dev moves the file to `tests/fixtures/traces/` (`git mv`).
- **Adjustment in `tests/trace.rs` (one line):** when 'not ported' fires while processing the answer of the **last** decision of a stretch, `replay` returned `n == total` and `segment` went on with the stack already inconsistent, failing with 'empty stack with no decision' (it happened in `ursafar-brogan`, seed 1, end of round 35: `on_ultimate_unlocked`). Now that case counts as the end of the stretch. With Arien × Brogan this never showed up.
- **All the new games stop at the first unported card effect** (`build_steps` or `build_defense_steps`), between the 2nd and the 17th decision. This is expected: each hero's parity check starts from there. The stretches from each resume point (`points`) also only advance up to the first unported effect, and those skipped because of unmodeled state (marker, token, card state) appear as 'skipped' in the test report.

| Hero | File | KB | Seed 1 | Seed 2 |
|---|---|---|---|---|
| Bain | `traces/bain-brogan.jsonl.gz` | 106 | 9 of 1501: light_crossbow: build_steps | 2 of 920: a_game_of_chance: build_steps |
| Brynn | `traces/brynn-brogan.jsonl.gz` | 131 | 4 of 1882: brynn_high_ground: build_steps | 5 of 1186: bear_trap: build_steps |
| Cordelia | `traces/cordelia-brogan.jsonl.gz` | 69 | 4 of 507: broom_for_improvement: build_steps | 2 of 1095: bewitch: build_steps |
| Cutter | `traces/cutter-brogan.jsonl.gz` | 99 | 4 of 1035: brace_for_impact: build_steps | 2 of 1259: bombardment: build_steps |
| Dodger | `traces/dodger-brogan.jsonl.gz` | 184 | 4 of 3066: death_trap: build_steps | 5 of 1579: dark_ritual: build_steps |
| Emmitt | `traces/emmitt-brogan.jsonl.gz` | 121 | 4 of 1331: temporal_punch: build_steps | 2 of 1485: reverse_time: build_steps |
| Garrus | `traces/garrus-brogan.jsonl.gz` | 146 | 2 of 1631: chilling_howl: build_steps | 2 of 1768: angry_strike: build_steps |
| Gydion | `traces/gydion-brogan.jsonl.gz` | 84 | 4 of 643: elementary_abjuration: build_steps | 2 of 1210: cantrip: build_steps |
| Hanu | `traces/hanu-brogan.jsonl.gz` | 141 | 4 of 1824: helping_hand: build_steps | 2 of 1601: fight_and_flight: build_steps |
| Ignatia | `traces/ignatia-brogan.jsonl.gz` | 142 | 2 of 1466: chaos_bolt: build_steps | 2 of 1643: abrupt_combustion: build_steps |
| Min | `traces/min-brogan.jsonl.gz` | 138 | 2 of 1058: fast_as_lightning: build_steps | 2 of 2060: crane_stance: build_steps |
| Misa | `traces/misa-brogan.jsonl.gz` | 91 | 4 of 699: focus: build_steps | 2 of 1395: challenge_accepted: build_steps |
| Mortimer | `traces/mortimer-brogan.jsonl.gz` | 176 | 4 of 2112: corpse_slam: build_steps | 2 of 2057: awaken: build_steps |
| Mrak | `traces/mrak-brogan.jsonl.gz` | 152 | 2 of 1210: fissure: build_steps | 2 of 2594: boulder_rush: build_steps |
| NebKher | `traces/nebkher-brogan.jsonl.gz` | 142 | 4 of 1422: fleeting_image: build_steps | 5 of 1833: diabolical_laughter: build_steps |
| Razzle | `traces-pendentes/razzle-brogan.jsonl.gz` | 118 | (not read by the test) | (not read by the test) |
| Rowenna | `traces/rowenna-brogan.jsonl.gz` | 117 | 2 of 1540: code_of_chivalry: build_steps | 11 of 1262: code_of_chivalry: build_steps |
| Sabina | `traces/sabina-brogan.jsonl.gz` | 87 | 4 of 885: listen_up: build_steps | 2 of 1052: back_to_back: build_steps |
| Silverarrow | `traces/silverarrow-brogan.jsonl.gz` | 146 | 4 of 1444: grasping_roots: build_steps | 5 of 1784: disorient: build_steps |
| Snorri | `traces/snorri-brogan.jsonl.gz` | 105 | 17 of 1306: runic_dagger: build_steps | 5 of 1218: inscribe_the_runes: build_steps |
| Swift | `traces/swift-brogan.jsonl.gz` | 102 | 4 of 1091: reload: build_steps | 2 of 1305: bounce: build_steps |
| Takahide | `traces/takahide-brogan.jsonl.gz` | 99 | 4 of 963: come_to_aid: build_steps | 5 of 1222: bushido: build_steps |
| Tali | `traces/tali-brogan.jsonl.gz` | 86 | 2 of 972: commune_with_spirits: build_steps | 2 of 882: cold_snap: build_steps |
| Tigerclaw | `traces/tigerclaw-brogan.jsonl.gz` | 161 | 2 of 2170: blink_strike: build_steps | 2 of 1592: blend_into_shadows: build_steps |
| Trinkets | `traces/trinkets-brogan.jsonl.gz` | 123 | 4 of 1108: early_prototype: build_steps | 2 of 1582: disruptor_jolt: build_steps |
| Ursafar | `traces/ursafar-brogan.jsonl.gz` | 160 | 2 of 2553: claws_that_catch: build_steps | 2 of 1103: angry_roar: build_steps |
| Wasp | `traces/wasp-brogan.jsonl.gz` | 123 | 2 of 931: magnetic_dagger: build_steps | 2 of 2056: lift_up: build_steps |
| Whisper | `traces/whisper-brogan.jsonl.gz` | 177 | 2 of 3087: death_seeker: build_steps | 2 of 1406: crimson_trail: build_steps |
| Widget | `traces/widget-brogan.jsonl.gz` | 99 | 4 of 1043: diversionary_strike: build_steps | 2 of 1262: all_aboard: build_steps |
| Wuk | `traces/wuk-brogan.jsonl.gz` | 166 | 4 of 1318: mystic_saplings: build_steps | 2 of 2745: gifts_of_nature: build_steps |
| Xargatha | `traces/xargatha-brogan.jsonl.gz` | 113 | 2 of 666: cleave: build_steps | 11 of 1833: cleave: build_steps |

**Time of `cargo test --release --test trace`** (cpus 4-7,12-15, nice 19, same conditions before and after; the test's 'finished in', without compilation): before 4.1 / 4.4 / 5.4 s; after 13.3 / 16.0 / 16.5 / 15.9 s. The test became ~3.5 times slower (+11 s). The cost is not in playing the games but in reading the JSON: the 60 new games add up to ~164 MB uncompressed (each decision carries the full state summary) and the test `initial_state_matches_the_reference`, which only loads and checks the creation, takes 7.8 s by itself. Per game, ~0.18 s. If it is a nuisance in the devs' cycle: recording only seed 1 cuts about half (~+5.5 s), and the dev can re-record with more seeds when the hero is ported.

## 9. What was not done and doubts

- **The numbers are a floor.** The sweep reads names; effects that go through engine functions (`rules.py`, `effect_manager.py`, `validation_*.py`) only show up if the body of a step or filter cites the enum. When porting, the dev will find queries that are not here; the 'Query in Python' column of section 4.4 is the starting point.
- **'Exists in Rust' is not 'accepts every argument'.** `--hero` lists, per card, the steps and filters; the exact argument (e.g. `MoveUnitStep(pass_through_obstacles)`) can only be checked by reading Rust's step. The merge of `MoveUnit` and `MoveUnitFull` from the patterns pass changes these points.
- **Sizes are a ruler.** The formula in section 3 weighs 150 lines per own mechanic; it is a relative estimate, not calibrated with hours of work. The 1.0 reference is `arien_effects.py` (558 lines of code), which asks for no new engine piece.
- **Test heroes.** Rogue and Knight stayed out of the batches and without recorded games. The inventory (`inventario-do-motor.md`, question 9) leaves open whether they enter Rust.
- **Cordelia** is playtest and is in the batches and in the games; outside the server's default pool.
- **Per-player view.** Bain (`card_guess`), Cordelia (`card_reveal`) and Takahide (face-down cards in the deck) change what each player sees. This belongs to the server (`domain/views.py`), not to the rules, and does not enter the batches.
