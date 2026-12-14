# Fork vs production: inventory for the shadow and the cutover

**Version 6 · 13/12/2026** (`rules-versions-3`): the Rust has the old branch of gate 10 too, so it plays rules versions 0 to 11 whole (section 3, status and table); the five human games that stopped on gate 10 now match, 21 of the 22 old-version games that production replays match, and the one left stops at the hand-made `ov_patch`.

**Version 5 · 13/12/2026** (`rules-versions-2`): the Rust has the old branch of the gates 2, 3, 4 and 7 as well, so only 10 is left (section 3, status and table); of the three human games that stopped on gate 3 (two) and gate 7 (one), two now match; the third stops at a hand-made `ov_patch` (the paragraph on the human games in section 3).

**Version 4 · 13/12/2026** (`rules-versions-1`): section 3 gains the status column: the Rust plays rules versions 0 to 11 (`Game::rules_version`, from the log header) and has the old branch of the gates 1, 5, 6, 8, 9 and 11; 2, 3, 4, 7 and 10 are still to port.

**Version 3 · 10/12/2026** (`turn-card-fixes`): section 0 gains "Rust-only fixes", the changes to production's rules that the Rust makes and proposes to Pedro (the first: a revealed card does not leave the turn slot before it resolves).

**Version 2 · 09/12/2026** (`production-rules`): the Rust now plays production's rules, version 11. Section 0 is new and says what became of each fork commit; sections 1 to 5 are the inventory as it was on the day it was made (version 1), kept as the record of what was compared.

**Version 1 · 09/12/2026** · first version: one row per fork commit that touches the rules, the server or the data; what stays, what leaves the rules, what the Rust has to learn.

`docs/diferencas-de-regra.md` (v1, 07/12) explains each rule change in prose, with the reasons. This file does not repeat the reasons. It adds what that file does not have: the category and the recommendation under Jonathan's decisions of 09/12, where each item lives in the Rust, the measured replay result, the production-side map of rules versions 0 to 11, the server/API and data comparison, and the CPython imitations.

**Decisions this inventory works under (Jonathan, 09/12):**

1. The Rust plays every rules version 0 to 11 exactly as production does.
2. The fork's rulings that only help the bot (offer narrowing, the v12 charge anchor, ...) leave the rules and become bot-only (or a separate branch; undecided).
3. The Rust uses its own RNG, not a CPython imitation.
4. Hero, card, effect and map data move to the Rust for good; the Python exporters stop.

**What was compared**

| | Ref | Date | Notes |
|---|---|---|---|
| Production | `upstream/main` = `0f9f937` | 01/11/2026 | Rules version 11, Python 3.11 (`.python-version`, CI). Checked on 09/12 with `git ls-remote`: GitHub's `main` is still `0f9f937`, so this is production's current code. |
| Fork | `ludoroo-ai` = `5239cd0` | 09/12/2026 | 251 commits ahead, 0 behind. `dc95744` (the commit the Rust was ported from) and `5239cd0` differ only in bot code. |
| Rust | `origin/main` = `5b9323e` | 09/12/2026 | (version 1) Played one rules version, 12 (`RULES_VERSION`, `src/engine/replay.rs`); another version in a log header is `ReplayError::Rules`. Since `production-rules` it plays 11, and the same error answers any other version. |

Method: `git log`/`diff` over `upstream/main..5239cd0`, plus a replay experiment. 128 random games (seeds 1 to 128; 4 maps; mixed heroes; up to 4 rounds each; 18,448 decisions: 13,328 `input` and 5,120 planning/other) were recorded on a production tree and replayed on a production tree (control) and on a fork tree, with `PYTHONHASHSEED=0` (the harness ran on Python 3.14; the CPython primitives were checked on 3.11 to 3.14, see section 5). Nothing in this repo or in the two Python trees was changed; the scratch trees were extracted with `git archive` and deleted afterwards.

**Measured result**

| Check | Result |
|---|---|
| Production control (record on production, replay on production) | 128 of 128 replay with 0 deviations |
| Fork rebuilds a production-recorded game | **118 of 128**; 10 fail |
| The 10 failures | 5 NebKher: production asked `CONFIRM_PASSIVE` "Laugh diabolically?", the fork asks nothing and goes on (`e21bb26`). 5 Gydion: production asked `SELECT_CARD` "Choose a prepared spell to cast", the fork does not ask it (no castable spell) and the next question is `CHOOSE_ACTION` "Confirm your action." (`879a7d8`) |
| Narrowed offers (fork offers a strict subset of production's) | All 128 games. 2,806 "Choose action for card" menus (128 games), 64 "Choose one" (37 games), 3 "Choose a prepared spell to cast" (3 games), 1 Mind Grip "choose one". Every recorded production answer was still accepted: the narrowing hides options, it does not reject them |
| Version-11 header on the fork | Keeps the old charge rule (`charge_anchor_filter` returns the plain adjacency filter below v12) |

The `MayRepeat` "repeat?" removal (`7995d5f`) did not occur in the 128 games, but it breaks old replays by construction (it finishes without asking, so a recorded YES/NO has no question left to answer).

---

## 0. Status: what became of each fork commit (`production-rules`, 09/12/2026)

The Rust plays production's rules: rules version 11, production's questions and production's offers, always. The fork's rulings that only help a bot live behind `Game::offer_filter` (a per-seat mask, off by default, zero cost when off; `probe::narrows`). The filter is on for every seat in self-play, generation, arena and the benchmarks and for the bot seats of the live server, never for a human. Answers are always accepted, whatever was offered.

| Fork commit(s) | Status in the Rust |
|---|---|
| `0d262f7`, `19e59d9` (v12 charge anchor) | **Removed.** `Filter::ChargeAnchor` is gone; Brogan's charges use `Adjacency(Enemy)`, Garrus's and Cutter's `Adjacency(Enemy, Hero)`, as in production. `RULES_VERSION` is 11 |
| `879a7d8` (dry run in the executed-card menu, the performed-by-another menu and Gydion's cast) | **Bot-only.** Filter off: production's full menu. Filter on: the menu is narrowed by the dry run, and when nothing would be left the full menu is kept (an action never ends without asking). Gydion's cast with nothing castable keeps the full list |
| `7995d5f` ("repeat?" with nothing to repeat) | **Bot-only.** Production asks YES/NO. Filter on: only NO is offered, as a forced question |
| `2e5a2da`, `07b9b0e` (a "choose one" mode with no target) | **Bot-only** |
| `51cb4b1`, `e43162c` (fast travel with nowhere safe) | **Bot-only** on the spell and performed-card menu. Production's own check on the normal turn menu stays in the rules |
| `8340c08` (re-run attack with no target) | **Bot-only** |
| `c6ecb50` (Gydion's school with no allowed spell, inside a dry run) | **Bot-only** |
| `e21bb26` (NebKher's laugh) | **Production's question is back** (`CONFIRM_PASSIVE`, "Laugh diabolically?", YES/NO). Filter on: only YES is offered, as a forced question |
| `b38f921`, `1e55629`, `6b76f3d` (the three fixes) | **Kept** (the lane respawn re-ask, the tie scope on the server, the mines path integer id) |
| the 12 neutral commits and the 4 merges | Unchanged |

A question the filter narrows to a single option is `Request::forced`. The bot side answers it without search or draw; the live server writes it to the log as an `input` with `"automatic": true`, search treats it as forced, and the training samples leave it out.

Beyond the fork's commits, the dry run now ignores an optional card choice followed by an action with nothing to target (Brogan's Throwing Axe and Spear, mode 2: "you may discard a card; if you do, target a unit in range 2"). The shared dry run counted the optional discard as "does something" and offered the attack with no target. A scan of every effect for "you may X; if you do, target ..." found only these two cards.

**Rust-only fixes** (on top of production's rules, from neither production nor the fork; proposed to Pedro). Each one changes what production offers in a state that production reaches with legal choices, so the Rust differs from production there and only there:

- **A revealed card does not leave the turn slot before it resolves** (`turn-card-fixes`, 10/12/2026; `docs/defeitos-do-python.md` section 9). An unresolved hero who lost his turn card hung the resolution in Python; the net that closes his slot (`resolve_next_action`) stays, and the two causes are fixed: (1) an effect bound to a card in the hand is not created (`create_effect`: Rock Solid retrieves itself before it creates its discard shield, which Whisper's Swift Justice makes Mrak do), and `active_shield_cards` never returns the turn's card nor a played card that is not resolved, so the shield card is not offered as a defense or a forced discard before it has resolved; (2) the turn's "discarded this turn" log is cleared after the closing steps (`advance_turn`) and not before them, and `RetrieveCard` takes the turn's slot only from the hero who is resolving that card (`resolution_owner`: Brynn's Peak Precision, "You may retrieve this card"), so Emmitt's Time Capsule never takes a revealed card. Parity on the recorded production games: the engine's traces and replays (every game of `tests/fixtures`) have no difference from this change. Two places met it and were handled: the bot's reading of a card in the hand during planning (`skill_changes_nothing`, `text_open` and the menu rehearsal in `bot/src`) now reads the card as played (`bot/src/text.rs`, `as_played`), so the rule of thumb is bit for bit what it was; and one recorded search, decision 52 of `m-3v3-razzle-min-gydion-nebkher-tali-emmitt-n9`, has a simulation that reaches the log's new clearing (reverting only that change makes the whole search equal again), so it joins `THE_RUST_SEARCH_LEAVES_PYTHONS_AT` in `bot/tests/search.rs`, the existing list of searches that are compared up to a decision and then only played from the tape. The narrow rule is the one the game's forum asked for (answer on the game's forum, relayed by Jonathan, 10/12): only a card in its owner's hand refuses the effect; an effect bound to a card in the discard starts normally (Rock Solid in the discard after Swift Justice: the shield exists and does nothing, because a card already in the discard cannot be discarded). How Swift Justice performs the action (the card's whole primary action, text included) is production's reading, right by the same answer, and is not touched.

**Logs and fixtures.** A log of rules version 12 is refused cleanly. `examples/migrate_log.rs` migrates our own logs once and never overwrites its input: it puts, where production asks and the log has no answer, the answer the fork gave, and moves `ov_rewind.to`. The seven replays in `tests/fixtures/replays/` were migrated, and `examples/digest_log.rs --check` compares the final state and the event stream with the digests recorded before the change (`tests/fixtures/migration/digests-v12.json`): six match exactly. The seventh, `8ea6a1597695`, was a game played on production, and the v12 build stopped at its decision 38 (`input: Invalid selection`: production asked NebKher's laugh and the fork engine did not); it now replays whole, 503 decisions, so its old digest (a stopped replay, 22 events) cannot match, and it is identical through decision 37. The recorded-game fixtures were re-recorded on production's rules with `tools/conferencia/regravar_fixtures.py` (`tools/conferencia/build_production_tree.py` builds the tree).

---

## 1. Rules differences, fork vs production

Categories: **gated** = version-gated rule; **narrow** = offer narrowing or a question removed; **fix** = bug fix production lacks; **neutral** = behaviour-neutral (speed, bot seams, metadata); **merge** = merge commit with no net change of its own against production.

Of the 251 commits, 30 touch `src/goa2/engine|scripts|data|domain` (the net diff is 31 files; `src/goa2/data` has no change). The other commits touch only the bot (`src/automata`), tests, docs or dependencies. Server commits are in section 2.

### 1a. Rule-visible commits (14)

"Old replays" = does a game recorded on production still rebuild on the fork. "Client sees" = what a production frontend would notice.

| Commit | What changes in play | Cat. | Old replays | Client sees | Where in the Rust | Recommendation |
|---|---|---|---|---|---|---|
| `0d262f7` | Brogan's charges (Mad Dash, Bullrush, Furious Charge) need an adjacent enemy the action can affect: an immune heavy or a hero immune to attacks is no anchor. Production: any adjacent enemy anchors (upstream audit §1.4) | gated (v12) | Yes: a v11 header keeps the old rule; production logs never carry 12 | Fewer destination hexes on the charge when the only neighbour is immune | `Filter::ChargeAnchor` (`src/engine/filters/mod.rs:120`, `filters/composite.rs:11`), used at `src/effects/brogan.rs:104`; constant `replay.rs:33` | Remove from rules (the rule goes back to `Filter::Adjacency(&[Tag::Enemy])`). If the bot needs it: bot-only filter that skips a charge whose only anchor is immune |
| `19e59d9` | Same anchor for Garrus's dash-push and Cutter's brace charges (hero anchor only); adds `charge_anchor_filter` | gated (v12) | Yes (same gate) | Same, for Garrus and Cutter | `src/effects/garrus.rs:121`, `src/effects/cutter.rs:216` | Same as `0d262f7` |
| `879a7d8` | Dry run ("probe", `engine/probe.py`) hides an attack/skill whose first choice is empty, in the executed-card menu, the performed-by-another menu and Gydion's cast. If nothing is left, the action **ends without asking** | narrow | **No** when the action ends with no question (5 of 128 games) | Attack/Skill missing from the menu; sometimes no question where production asks | `src/engine/probe.rs`; `steps/cards.rs:592,1016,1184`; `steps/spells.rs:112-115` | Move to a bot-only filter. Rules must offer the full production menu and ask |
| `7995d5f` | "Repeat?" is not asked when the repeat could do nothing (Xargatha's Cleave next to an immune hero) | narrow | No (question removed; not hit in 128) | The "repeat?" prompt disappears | `steps/utility.rs:594` (`MayRepeatOnce`) | Bot-only filter (bot answers NO without the rules skipping the question) |
| `2e5a2da` | A "choose one" mode with nothing to target is not offered (Wuk's Tree Slam); the dry run also runs the steps queued below | narrow | Yes (answers still checked against every mode) | Mode missing from the list | `steps/selection.rs:476-503` | Bot-only filter |
| `07b9b0e` | Inside a dry run, a "choose one" with no useful mode aborts, so the attack is not offered | narrow | Yes | Attack missing from the menu | `steps/selection.rs:503` | Bot-only filter |
| `51cb4b1` (engine part) | Fast travel with nowhere safe to go is not offered in the spell/performed-card menu (first version also rejected the answer; `e43162c` fixed that) | narrow | Yes after `e43162c` | Fast Travel missing | `steps/cards.rs` (`action_options`, `perform_card_action`: `fast_travel_has_safe_zone`) | Bot-only filter |
| `e43162c` | The fast-travel check narrows only the offer, so games recorded before `51cb4b1` rewind | narrow | Yes (this is the fix) | None beyond `51cb4b1` | same | Goes away together with `51cb4b1` |
| `8340c08` | A re-performed attack with no target is not offered next to Clear (Reload!); a rejected spell-menu answer re-asks the same narrowed menu | narrow | Yes | Attack missing next to Clear | `steps/cards.rs:542` (`perform_primary_action`), `:750` (`replacement_action`) | Bot-only filter |
| `c6ecb50` (engine part) | In a dry run, a spell school with no allowed spell prepared (Gydion, first round) aborts the action | narrow | Yes (only while probing) | Nothing on its own | `steps/spells.rs:112` | Bot-only filter |
| `e21bb26` | NebKher laughs without being asked: the `CONFIRM_PASSIVE` "Laugh diabolically?" is removed; `HERO_LAUGHED` and `AFTER_LAUGH` unchanged | narrow (question removed) | **No** (5 of 128 games) | The confirm prompt never arrives | `steps/passives.rs:162` (`laugh`) | Restore the question in the rules; the bot answers YES automatically. Jonathan's ruling (05/12); only worth taking to Pedro if he wants it in production |
| `b38f921` | A lane respawn re-asks for the minion once the hex is chosen (production forgets the hex and offers hexes again if the step is re-resolved) | fix | Yes | After an undo in the middle of the two-round respawn, the minion question comes back instead of the hex list; found by the search (crash `RootMismatchError`), human path not reproduced | `engine/end_phase.rs:1236-1259` | Propose to Pedro as a fix; harmless to keep (only fires on re-resolve) |
| `1e55629` | On a tie inside a team, only the tied heroes may answer "who acts first"; server rejects a teammate outside the tie with `NotYourTurn` | fix | Yes (check is on live submit, not on rebuild) | A teammate outside the tie gets an error if they click; the `master` frontend shows the choice to the whole team. Jonathan decided on 07/12 to keep it and accept the screen defect | `engine/session.rs:962-1000` (`check_turn`) | Propose to Pedro as a fix. Until he agrees: an expected, listed difference in the shadow |
| `6b76f3d` | The mines path choice accepts the integer form of its option id (bots answered `0`, the step compared `"0"` and looped 256 times) | fix | Yes | None for string-answering clients | `steps/movement.rs:437` (`mine_path_choice`) | Keep (accepts both); propose to Pedro, one line |

### 1b. Behaviour-neutral commits and merges (16)

| Commit | What it is | Cat. | Where in the Rust / note | Recommendation |
|---|---|---|---|---|
| `7e75671` | Bot runtime seams: `domain/card_knowledge.py`, `public_revealed_cards` (records cards everyone saw; decides nothing), `create_rollback_snapshots`, `bot_specs` in the save | neutral | `Game::tracks_reveals`, `HeroState::revealed` (`domain/state.rs:229-333`), `GameOptions { undo }` (`engine/session.rs:268`) | Nothing (off-by-default option) |
| `851f96a` | Learned-model adapters; `GameState.game_type` is now kept | neutral | `State::game_type` (`domain/state.rs:218`) | Nothing |
| `22cef92` | `stop_before_step` hook, `is_attack_immune_to_actor`, live-card rebinding, `"automatic": true` on bot `input` records | neutral | `Halt`/`process_stack_until` (`engine/mod.rs:508-523`); `automatic` in `server/src/live/bot_side.rs:562-575` | Nothing; the record flag is a log-format extension (section 2) |
| `5d7d5e5` | Speed: fast travel and topology work cached in rollouts (author's check: byte-identical final state) | neutral | Rust has its own implementation | Nothing |
| `3e1ed60` | Speed: hex arithmetic skips pydantic validation (same hash and order) | neutral | n/a | Nothing |
| `37945ca` | Speed: search clones share tiles; one validator per process | neutral | n/a | Nothing |
| `2619430` | Speed: candidate-independent filter work done once per selection | neutral | n/a | Nothing |
| `e818e8e` | Speed: shallow card copy | neutral | n/a | Nothing |
| `a8b733a` | Speed: 14% faster teacher simulations, "identical results" | neutral | n/a | Nothing |
| `b5394b0` | Rule-of-thumb fixes; engine speed (dry-run "choose one" stops at the first useful mode; tokens copied shallowly) | neutral | `steps/selection.rs:493` | Nothing |
| `d7608ed` | Find Familiar copied: options carry `metadata.revealed_to_chooser` (the chooser already saw the names in production) | neutral | `steps/spells.rs:76` (only in the live-bot info closure) | Nothing; not on the wire (`SELECT_CARD` serializes id and text only) |
| `9e362bc` | Same flag on the cast-a-prepared-spell menu | neutral | `steps/spells.rs:76` | Nothing |
| `22f4b23` | Merge: syncs upstream fixes (minion return, effect timing) | merge | Net diff equals production | Nothing |
| `ddc46d2` | Merge of production of 28/09 | merge | No effect on the net diff | Nothing |
| `8729dc9` | "Land the Gen1 stack": same content as `22cef92` | merge | See `22cef92` | Nothing |
| `314948e` | Merge of `upstream/main` (19 fixes) into the fork | merge | Brings nothing of its own | Nothing |

### 1c. Totals and consequences

| Category | Commits | Recommendation |
|---|---|---|
| gated | 2 | Remove from rules; bot-only if wanted |
| narrow | 9 (8 offer narrowing + 1 question removed, `e21bb26`) | Remove from rules; bot-only filter (laugh: bot answers YES) |
| fix | 3 | Propose to Pedro |
| neutral | 12 | Nothing |
| merge | 4 | Nothing |

- **Fixtures.** The 80 recorded-game files in `tests/fixtures/traces/` (and the other fixture sets recorded by `tools/conferencia/trace_games.py`) were recorded on the fork. They store the offered options per decision, so every narrowed menu is baked in. Moving the narrowing out of the rules widens those offers: expect these fixtures to fail until re-recorded against production rules (`regravar_fixtures.py --ref <production tree>`).
- **Implementation shape.** What the bot needs (`choice_does_something`, the dry run) should be a per-game option that is off for the rules path and costs nothing when off (`CLAUDE.md`: features only the live game or the bot need are on/off per game).
- **A rules version 12 does not exist in production.** If production adds its own 12, the numbering collides (`docs/diferencas-de-regra.md`, decision point 3). Once the charge anchor leaves the rules, the Rust should stop claiming 12.

---

## 2. Server and API differences

`src/goa2/server` has 8 modules changed (`app`, `errors`, `models`, `registry`, `replay`, `routes_games`, `time_control`, `ws`) and 4 new ones (`bot_factory.py`, `bot_models.py`, `bots.py`, `bounded_compute.py`). "Production client can trigger" = a client that never sends the new field and never uses a bot seat.

| # | Difference | Commits | Production lacks | Production client can trigger? | Can stay as an extension? | Where in the Rust |
|---|---|---|---|---|---|---|
| 1 | `POST /games` accepts `bots: {hero_id: {kind: random\|heuristic\|ismcts, search}}`; `ready` auto-readies bot seats; a bot task drives the game after each mutation and each timer expiry; `registry.removed` guards the deadline worker | `7e75671`, `851f96a`, `22cef92`, `6e3a275`, `fc8cfa5`, `dc95744` and other bot commits | Everything | No. Without `bots`, `bot_specs` is empty and every new branch is skipped (`if game.bot_specs ...`) | Yes | `server/src/bot_spec.rs`, `bots.rs`, `live/bot_side.rs`, `registry.rs` |
| 2 | Replay log: `input` records written for a bot answer carry `"automatic": true`; rebuild freezes the undo before applying one | `22cef92` | The key and the rebuild branch | No (only bot answers write it; a production rebuild ignores an unknown key) | Yes | `live/bot_side.rs:562-575`; `engine/replay.rs` |
| 3 | `validate_tie_breaker_scope` on REST and WebSocket `submit_input`: `NotYourTurn` for a teammate outside the tie | `1e55629` | Yes | **Yes**: a teammate who is not tied and clicks | No: it changes a response. Fix to propose, or an expected difference | `engine/session.rs:962-1000` |
| 4 | Save format (`save_game`): adds `bot_specs`; `GameState` gains `game_type` (default LONG) and `public_revealed_cards` (default empty, so old saves load) | `7e75671`, `851f96a` | Yes | No | Irrelevant for the Rust: its save is the replay log plus `games/<id>.meta.json` (`server/src/store.rs`), not a state dump | n/a |
| 5 | Request option metadata `revealed_to_chooser` (spell options) and a note in `docs/CLIENT_INTEGRATION_GUIDE.md` | `d7608ed`, `9e362bc` | Yes | No: `InputRequest.to_dict()` sends `id` and `text` only for `SELECT_CARD` | Yes | `steps/spells.rs:76` |
| 6 | NebKher's `CONFIRM_PASSIVE` "Laugh diabolically?" is never sent | `e21bb26` | Yes (production sends it) | **Yes**: it is a different request sequence | No: see section 1 | `steps/passives.rs:162` |
| 7 | Narrowed `CHOOSE_ACTION`, `SELECT_NUMBER`, `SELECT_CARD` options and skipped `CONFIRM`s | section 1 | Yes | **Yes** | No: see section 1 | section 1 |
| 8 | Process: imports `automata.search` (search pool prewarm, `GOA2_PREWARM_WORKERS`, `GOA2_HYBRID_VALUE_MODEL`), lifespan drains bot tasks before the pools | `7e75671`, `fc8cfa5` | Yes | No | Yes | n/a |

Not changed by the fork (checked with `git diff upstream/main 5239cd0`): `routes_overrides.py`, `overrides.py`, `map_paths.py`, `visibility.py`, `routes_replays.py`, `routes_shares.py`, `routes_heroes.py`, `domain/events.py`; no view builder serializes the new `GameState` fields, so REST/WebSocket views, event payloads and per-player views are identical apart from rows 3, 6 and 7. The replay header is identical (`v`, `type`, `seed`, `tie_breaker_team`, `rules_version`, `engine`, ...); the fork writes `rules_version: 12` on new games, which production cannot honour.

**Shadow notes (not differences, but a shadow comparison hits them).** Production `request_id` is `uuid4` (`domain/input.py`); the Rust derives it, so the shadow must ignore it. Game ids and tokens are `uuid4`. Production's draft shuffles and the timer fallback use unseeded `random.Random()` / `SystemRandom` (`routes_draft.py:301,347`, `time_control.py:495`): they cannot be compared.

---

## 3. Rules versions 0 to 11

Source: production `src/goa2/domain/rules_version.py` (v1 to v11) and 24 reading sites in 20 files (`grep rules_version`). A game keeps the version it was created under; a log header without `rules_version` means 0. **Status (13/12/2026, `rules-versions-1`):** the header's version goes into `Game::rules_version` (`replay::build_tracking`; `create_game` sets 11, so the live server, the bot and the generation play 11), `replay.rs` accepts 0 to 11 and refuses a version above 11 with `ReplayError::Rules`, and a rule reads it through `game.rules_since(domain::rules_version::<CONSTANT>)`. The Rust keeps the old branch of all eleven gates, so a game of any version from 0 to 11 is played by its own rules. Production's views and REST responses do not carry the version (only the replay header and the saved state do), and neither do the Rust's: the log header is where the Rust keeps it (`meta.json` and `GameOptions` do not need it, a restart rebuilds the game from the header).

How each ported gate is checked: one recorded game per gate (`tests/fixtures/traces/rules-gateNN-*.jsonl.gz`, recorded by production under version N-1 with `trace_games.py --rules-version`, found with `hunt_versions.py`). `games_follow_the_reference` redoes it under N-1 and it has to match; `rules_gate_games_need_the_old_branch` redoes it under N and it has to fail. Gates 4, 10 and 11 have no drawn game, so their games are staged (`gravar_situacoes.py --tema rules-gate04`, `--tema rules-gate10` and `--tema rules-gate11`): for gate 4, a minion that Tali's Totem saves under Hanu's Fight and Flight; for gate 10, ten short games, one per site and each staged so that the old branch is visible (details in the row of gate 10 and in `docs/construcao.md`). A 30-seed hunt of Bain against Brogan and against Arien found no drawn game that differs at gate 10: the forced move needs a target whose discard pile is empty, the ultimates need level 8 and the repeats differ only under Enfeeblement or an action passive. Gate 3 shows only in the views, so its game was found by the views (the first difference is the hero's view at decision 70), not by the decision log.

On the human games (365 human-game logs, kept outside the repo; a log's own version against production's replay at that version): the 335 that already matched on version 11 or on their own version still match; of the 22 old-version games that production replays, 21 now match (first gate 1: 11 games, gate 3: 1, gate 6: 1, gate 7: 1, gate 10: 5, gate 11: 2) and 1 stops (first gate 3) at an `ov_patch` that the players made by hand to repair the old Hurry Up! (`add_effect` of a delayed trigger with the free id `fix_..._init_restore`, the source `"system"` and the finishing step `restore_card_initiative`): the Rust's `add_effect` only takes ids of the form `eff_e_<number>` and a unit as the source (`effect_from_payload`), so the log stops there, before any rule differs. The first gate of a game is the lowest version at which production's final state differs from its own version's (found by a binary search over the versions).

| v | Constant | Production site(s) | Below v (old behaviour to port) | From v (what the Rust has) | Rust location | Size |
|---|---|---|---|---|---|---|
| 0 | default | `domain/state.py:56`, `server/replay.py:426` | All of the old branches below | n/a | `replay.rs:156` | n/a |
| 1 | `REPERFORM_OFFERS_REPLACEMENT` | `steps/cards.py:1908` | A re-performed primary does not offer Fast Travel / Clear | Offered when it would do something | `steps/cards.rs:750` (`replacement_action`) | S, ported: `rules-gate01-reperform-v0` |
| 2 | `ATTACK_IMMUNITY_COVERS_WHOLE_ACTION` | `filters_units.py:293`, `effect_manager.py:129`, `rules.py:327` | "Basic" = card colour gold/silver; read from a context flag that only `AttackSequenceStep` sets, so earlier choices see a non-basic attack; the effect does not store the origin flag | `card.is_basic`, read from the performed card for the whole action; effect stores `origin_attack_is_basic` | `engine/combat.rs` (`attack_is_basic`, `basic_by_colour`), `engine/filters/mod.rs` (`Bound::Immunity`), `engine/active.rs` (`create_effect`), `snapshot.rs` | M, ported: `rules-gate02-immunity-v1` |
| 3 | `HURRY_UP_INITIATIVE_OVERRIDE` | `steps/cards.py:120` | `_overwrite_until_end_of_turn`: initiative overwritten by an effect until end of turn | `initiative_override` on the card while unresolved | `steps/cards.rs` (`set_card_initiative`, `overwrite_until_end_of_turn`, `restore_card_initiative`), `domain/state.rs` (`CardInst::PRINTED`) | M, ported: `rules-gate03-hurryup-v2` (the old Hurry Up! shows only in the views; it also needs v7's old branch) |
| 4 | `TARGET_DEFEAT_LOG` | `ursafar_effects.py:560`, `hanu_effects.py:506`, `tali_effects.py:603,654` | "If the target is (not) defeated" reads `block_succeeded` / a victim key in the context | Reads the defeat log | `steps/utility.rs` (`target_defeated_in_attack`); `effects/{ursafar,hanu,tali}.rs` | M, ported (3 heroes, 4 sites): `rules-gate04-defeat-v3` (staged) |
| 5 | `EMPTY_MEANS_NOT_OBSTACLE` | `dodger_effects.py:102` | Empty = `not tile.is_occupied and not tile.is_terrain` | Empty = not an obstacle for the actor | `effects/dodger.rs`, `engine/filters/hex.rs` | S, ported: `rules-gate05-empty-v4` |
| 6 | `TOKENS_CANNOT_CROSS_MINES` | `validation_terrain.py:175` | A moved token (Widget's Pyro) crosses mines | Blocked | `engine/rules.rs` (`is_passable_token_for`), `engine/filters/geometry.rs` | S, ported: `rules-gate06-mines-v5` |
| 7 | `THIS_TURN_OUTLASTS_END_OF_TURN` | `engine/phases.py:485` | `expire_active_turn_effects` before the end-of-turn triggers | `collect_turn_expiry`: "this turn" effects last through the finishing steps | `engine/phases.rs` (`end_turn`) | M, ported: `rules-gate07-outlasts-v6` |
| 8 | `SIGILS_BIRD_SINGLE_TARGET_PROMPT` | `snorri_effects.py:814` | The bird's target filter is `RangeFilter(1)` only | One prompt for adjacent units and minions together | `effects/snorri.rs` (`rune_sigils`) | S, ported: `rules-gate08-sigils-v7` |
| 9 | `ROLLING_STONE_SKIPS_DENIED_SPACES` | `filters_geometry.py:470` | Budget skip tests `tile.is_obstacle` | Tests `is_obstacle_for_actor` | `engine/filters/geometry.rs` (`MaxEmptySpacesInLine`) | S, ported: `rules-gate09-rolling-v8` |
| 10 | `SHARED_ACTION_LIFECYCLE` | `steps/movement.py:1871`, `steps/utility.py:398`, `min_effects.py:848`, `tigerclaw_effects.py:1028,1096`, `bain_effects.py:532,670`, `silverarrow_effects.py:224`, `razzle_effects.py:74` | Forced moves and hand-built repeats are not full actions: old step lists (`_build_primary_movement_steps` / `MoveSequenceStep`), repeats not wrapped, `should_offer_passive` always True (Min, Tigerclaw), Tigerclaw destination key `target_hex`, Bain's retrieve not wrapped and its Wndy gate `guess_wrong`, Silver Arrow's single list, Razzle without `CanRepeat` | Full action lifecycle (`_as_separate_action`, `can_repeat_action`, `MayRepeatOnce`) | `steps/cards.rs` (`force_defense_card_movement`, `swap_actor_around`, `forced_movement_before_lifecycle`), `steps/utility.rs` (`MayRepeat::resolve`), `effects/{min,tigerclaw,bain,silverarrow,razzle}.rs` (`silverarrow.rs`: `rain_of_arrows_before_repeats`) | L, ported: `rules-gate10-lifecycle-v9` (staged, 10 games, one per site; below) |
| 11 | `TOKENS_BLOCK_HERO_RESPAWN` | `steps/combat.py:1031` | A token on the spawn point does not block a hero respawn | Blocks; only minions clear it | `engine/end_phase.rs:961` (`respawn_hero`), `:376-379` | S, ported: `rules-gate11-respawn-v10` (staged) |

**Gate 10, site by site** (`rules-gate10-lifecycle-v9`, staged by `gravar_situacoes.py --tema rules-gate10`: ten short games recorded by production under version 9, all with the views; every one is a staged game, none is drawn). Each game is the only one that breaks when its own old branch is taken out (checked one site at a time: with the site's old branch taken out, its game fails under version 9 and no other game of the fixture does; under version 10 the game diverges at the decision in the last column; the Swift Justice branch as a whole, without the split into primary and secondary, fails both of its games).

| Seed | Staged game | Site (old branch) | What shows | Decision that differs under 10 |
|---|---|---|---|---|
| 2121 | Whisper x Brogan: Swift Justice against a hero with an empty discard pile, a movement item on the victim | `forced_movement_before_lifecycle`, secondary: `MoveSequence` without `range_stat` | the forced move offers "Range 3" (the card's value); from version 10 the item counts (range 4) | 12 |
| 2122 | Whisper x Snorri: Snorri defends with Safe Passage, level 8, four runes set | `forced_movement_before_lifecycle`, primary: the card's own movement steps with the forced flags injected | Rune Mastery (before every action) is not asked before the forced move; from version 10 it is | 13 |
| 2123 | Min x Dodger (Enfeeblement): Flurry of Blows | `should_offer_passive` (Min) | Flurry is offered although Enfeeblement forbids repeating | 17 |
| 2124 | Tigerclaw x Dodger (Enfeeblement): Cloak and Daggers | `should_offer_passive` (Tigerclaw) | Cloak and Daggers is offered although Enfeeblement forbids repeating | 12 |
| 2125 | Tigerclaw x Brogan: Cloak and Daggers repeats a movement | the destination key `target_hex` | the repeat moves to the first destination without asking; from version 10 it asks again (`cd_repeat_dest`) | 13 |
| 2129 | Snorri x Brogan, level 8, Runic Battleaxe repeats on a minion | `MayRepeat::resolve` (the template is not wrapped as a separate action) | Rune Mastery is not asked before the repeat; from version 10 it is | 17 |
| 2130 | Silverarrow x Dodger+Brogan (Enfeeblement): Rain of Arrows | `rain_of_arrows_before_repeats` (one list) | the second hero shot is asked although Enfeeblement forbids repeating | 18 |
| 2126 | Bain x Dodger (Enfeeblement): We're Not Done Yet! | the Wndy gate `guess_wrong` | the consolation choice is asked although nothing may repeat | 15 |
| 2127 | Bain x Dodger (Enfeeblement): Another One! | the end-of-turn retrieve is the plain list | the retrieve repeats although Enfeeblement forbids it; from version 10 it does not | 16 |
| 2128 | Razzle x Dodger (Enfeeblement): Spectacle | `repeating_piece_filters` without `CanRepeat` | the repeater is selected although Enfeeblement forbids repeating | 13 |

**Honest size estimate** (my judgement from reading the sites; nothing was written): 6 small (a conditional with the old one-liner and a test: v1, v5, v6, v8, v9, v11), 4 medium (v2, v3, v4, v7: the old branch needs code the Rust never had), 1 large (v10). That is about 15 to 25 developer-days with the plumbing, **plus** a differential test per gate. The old branches are only reachable on logs of the old version, so each gate needs a production-recorded game of that version that exercises it; the harness used here can record them (`GameSetup.create_game(rules_version=N)`). Without those games, "plays 0 to 11 exactly" is unproven. The old code is readable in production, which still carries both branches.

Why 0 to 10 matter at all: live production games start at 11 today. Versions 0 to 10 matter only for old replays, rewinds of old games and any in-flight game created before the last upgrade.

---

## 4. Data differences

| Data | Production source | Fork | Repo copy | Verdict |
|---|---|---|---|---|
| Heroes and cards (`data/heroes.json`, 35 heroes) | `src/goa2/data/heroes/*.py` | No change (`git diff upstream/main 5239cd0 -- src/goa2/data` is empty; last data commit `be9dae9` is common history) | Production export equals the repo file byte for byte except the `reference_commit` header line | Identical |
| Effects table (`data/effects.json`, 596 effects, 22 spells) | `src/goa2/scripts/*_effects.py` | Brogan, Cutter, Garrus scripts change (charge anchor) but no hook, passive or aura changes | Repo file equals the fork export with the bot package importable. A production-only export differs in **one effect**: `metamorphosis` (Xargatha's ultimate), 22 lines | Identical data; **export-environment artifact** below |
| Maps (`data/maps/*.json`, 6 maps) | `src/goa2/data/maps/*.json` + `source_csv/` | No change | Byte-identical to production and fork | Identical |
| Overrides catalog (`data/overrides_schema.json`) | `server/routes_overrides.py` | No change | Production export, fork export and repo file are byte-identical (19 operations, 7,497 bytes) | Identical |
| Hook list (`tests/fixtures/ganchos.json`) | classes in `scripts/` | Same hooks | Production export equals the fork export; equals the repo file except `reference_commit` | Identical |

**The artifact.** `export_effects.py` dumps each stat aura's `count_filters` with `model_dump`. Run where the bot package (`automata`) is importable, the dump carries the filter fields (`relation: ENEMY`, `min_range`, `max_range`, ...). Run on a production-only tree, or on the fork with no bot imports, the same filters come out as bare `{"type": "team_filter"}` / `{"type": "range_filter"}`. The Rust reads those fields (`aura_filters`, `src/effects/mod.rs:208`): with the bare form the aura gets `None` and the live game reaches `not_ported!` (`mod.rs:~427`). I did not trace the Pydantic mechanism; the difference is reproducible (fork with the shim equals production's export, fork with `automata` equals the repo file).

### 4a. Which data the Rust should freeze

Freeze the **repo's current files**. They already equal production's data everywhere except where noted.

| Field | Production | Fork | Freeze |
|---|---|---|---|
| Every field of `heroes.json` (cards, stats, ultimates, spells, `difficulty_stars`, `is_playtest`) | = repo | = repo | Repo (equal to both) |
| `heroes.json` `reference_commit` | n/a | `dc95744` in the repo | Rewrite to `0f9f937` or the production commit actually frozen, then stop maintaining; the Rust ignores it |
| `effects.json` `metamorphosis.stat_auras[*].count_filters` | Bare `{"type": ...}` when exported without the bot package | Full filter fields | **The repo's full form.** Never regenerate it from a production-only environment |
| Everything else in `effects.json` | = repo | = repo | Repo |
| `data/maps/*.json`, `data/overrides_schema.json`, `tests/fixtures/ganchos.json` (apart from `reference_commit`) | = repo | = repo | Repo |

Two things to settle before the exporters are deleted. First, `git fetch upstream` and re-run the diff: production's data may have changed after 01/11 (Pedro keeps writing heroes in Python). Second, choose the freeze date: after it, a production card or hero change has to be ported by hand, and nothing warns when the two drift. The fork never touched the data, so production is the only source that can drift.

### 4b. Everything in the repo that reads or regenerates this data from Python

| Kind | Path (line) | What it does |
|---|---|---|
| Exporter (delete) | `tools/conferencia/export_heroes.py` | Writes `data/heroes.json` from the reference's `HeroRegistry` (imports the Knight and Rogue test heroes too) |
| Exporter (delete) | `tools/conferencia/export_effects.py` | Writes `data/effects.json`; imports `automata.runtime.effects` (the artifact above) |
| Exporter (delete) | `tools/conferencia/export_overrides_schema.py` | Writes `data/overrides_schema.json` by calling the real FastAPI route |
| Exporter (delete) | `tools/conferencia/export_ganchos.py` | Writes `tests/fixtures/ganchos.json`; imports `automata.runtime.effects` |
| Writes fixtures from reference maps | `tools/conferencia/dump_board.py` | Writes `tests/fixtures/board/*.json` (6 maps) from `data/maps` of the reference |
| Reads reference code and the repo JSON | `tools/conferencia/catalogar_herois.py` (l.6-7, 233-234) | AST sweep of the reference's `*_effects.py` plus `data/effects.json` and `data/heroes.json` |
| Reads repo JSON (Python tool) | `tools/conferencia/cobertura.py` (l.22, 56-66, 93) | Hero and effect lists from `data/heroes.json` and `data/effects.json`; survives, but is a Python script |
| Reads maps from the reference tree | `tools/conferencia/trace_games.py:89`, `tools/servidor/gravar_prejogo.py:69`, `tools/regua/python_random_games.py:35`, `tools/regua/record_answers.py:80` | `REF_MAPS` / `{ref}/src/goa2/data/maps/{map}.json`, not the repo copy. Repoint to `data/maps` or delete with the Python tools |
| Rust embeds the files | `src/data.rs` (l.1-2, 293, 316, 329), `src/effects/mod.rs` (l.7-8, 277, 334), `src/domain/board.rs` (l.212, 225-249), `server/src/rest.rs` (l.82-84), `src/effects/gydion.rs:7` | `include_str!` of the files; the comments name the Python exporters and need rewording |
| Test premised on Python as source | `tests/effect_arms.rs` (l.7-8, 30, 324) | Requires an arm for each hook Python defines, using `ganchos.json`. With the data frozen it still passes, but its premise (a new Python hook does not pass in silence) ends. Freeze the fixture or retire the test |
| Fixture regenerated from Python | `tests/fixtures/ganchos.json`, `tests/fixtures/board/*.json`, `tests/fixtures/py_values.json` (from `py_values.py`, CPython values; keep while `src/py.rs` stays) | See above |
| Docs | `docs/construcao.md` l.12, 82, 222, 308, 385, 463, 632, 784, 915, 1463; `docs/pesquisa/servidor-rust.md` l.182, 292; `docs/pesquisa/catalogo-dos-herois.md` l.5, 20-25; `docs/pesquisa/inventario-do-motor.md` l.129 (maps and `source_csv`); `docs/varredura-python.md` l.191, 382 | Mention the exporters and "exported from Python" |
| Tooling strings | `tools/varredura/julgamentos.py` l.130, 145, 185 | Judgement texts that cite `export_heroes.py` and `data/effects.json` |
| Metadata | `data/heroes.json:2`, `tests/fixtures/ganchos.json` `reference_commit` | The Rust ignores both (`tests/bot_fixtures.rs` has its own `ref.commit`) |

`CLAUDE.md` and `README.md` do not mention the exporters (`README.md:178`, `tools/conferencia/bot`, is unrelated); nothing to change there for this decision. `source_csv/` (the map sources) exists only in Python and is not in this repo.

---

## 5. CPython imitations

`src/py.rs` imitates five things. Callers:

| Primitive | What it imitates | Rust callers | Used by the rules? |
|---|---|---|---|
| `str_hash` + `PySet` | `hash(str)` with `PYTHONHASHSEED=0` (SipHash-1-3, seed 0) and the iteration order of a `set` of strings | `engine/rules.rs:951-954` (the order of the mines on a mine path) | Yes: the only place found where a string-set order feeds an outcome |
| `hex_hash`, `set_order`, `union_order` | `hash((q, r, s))` and `set` order for hexes | `domain/board.rs:450-452, 583-592` (zone hex order, outside tiles) | Yes (board build). Independent of `PYTHONHASHSEED`: tuple-of-int hashing is not randomized |
| `PyRandom::from_int(seed).choice([RED, BLUE])` | `random.Random(seed).choice` for the initiative coin | `domain/state.rs:1177` | Yes |
| `PyRandom::from_text("goa2:mine-supply:{seed}").shuffle` | Order of the 4 mines (2 blast, 2 dud) | `domain/state.rs:1137` | Yes |
| `PyRandom` elsewhere, `float_sum` | Bot, draft and generation randomness; `math.fsum`-style sums | `server/src/draft.rs`, `draft_registry.rs:221-230`, `bots.rs:104`, `live/bot_side.rs`, `bot/src/*` | No (bot and draft; Rust is the reference there since 09/12) |

**What a shadow comparison needs from production once the Rust uses its own RNG**

- **The coin.** Production's lobby path (`routes_games.py:127`) calls `record_setup` without `tie_breaker_team`, so the header holds `null` and the coin is `random.Random(seed).choice([RED, BLUE])` (`engine/setup.py:177`). Only the draft path (`routes_draft.py:143`) records the resolved coin. With its own RNG the Rust draws a different coin. The shadow needs the resolved coin: the harness can read `state.tie_breaker_team` from the production game it drives, or production writes it in every header (a one-line change).
- **The order of the 4 mines.** `random.Random(f"goa2:mine-supply:{seed}").shuffle(...)` (`engine/setup.py:225`) is recorded nowhere. The shadow needs it as an input: the harness reads it from the production token pool, and the Rust accepts it in the header (a new optional field) or a shadow-only override.
- **Mine order on a path.** The set of mine ids is a string set. Production does not pin `PYTHONHASHSEED` (`git grep PYTHONHASHSEED` on `upstream/main` finds nothing outside `tests/`, so no Docker, CI or run script sets it). In a production process with a random hash seed, the order in which mines trigger on a path with two or more mines changes from run to run, and so do the option indexes of the mine-path choice. A shadow can match only a production process started with `PYTHONHASHSEED=0` (the Rust imitates seed 0), or must compare mine events as sets. This is also a latent non-determinism in production's own replay rebuild across processes; I did not test it.
- **Rebuilding production logs.** A production lobby log needs the coin from `seed` and the mine order from `seed`. With the Rust's own RNG it cannot rebuild old production logs (replays, rewinds, in-flight games) unless it keeps the CPython imitation for that purpose, or the old logs are migrated by writing the resolved coin and mine order into their headers first. This follows from decision 3 and from the need to play 0 to 11: it has to be decided together.
- **Python version.** The CPython primitives (`str_hash`, `hex_hash`, MT19937 `seed`/`choice`/`shuffle`, `random.Random("text")`) gave identical results on 3.11, 3.12, 3.13 and 3.14 with `PYTHONHASHSEED=0`. Without the pin, only `hash(str)` and string-set order varied. Production runs 3.11.

I did not audit every `set` iteration in production's Python. The evidence that the string-set order matters in exactly one place is that the Rust port, which was checked decision by decision against Python with `PYTHONHASHSEED=0`, needed an imitation there and nowhere else.

---

## Summary

| Item | Count |
|---|---|
| Fork commits that touch engine/scripts/data/domain | 30 |
| gated (v12 charge anchor) | 2 |
| narrow (offer narrowing or question removed) | 9 |
| fix (production lacks) | 3 |
| neutral | 12 |
| merge, no own diff | 4 |
| Replays of production games that break on the fork | 10 of 128 (NebKher laugh 5, Gydion cast 5) |
| Games with a narrowed offer on the fork | 128 of 128 |
| Rules-version gate sites in production | 24, in 11 versions (6 small, 4 medium, 1 large) |
| Server/API differences | 8; 3 a production client can trigger (tie scope, laugh, narrowed offers); 5 can stay as extensions |
| Data files that differ between production and fork | 0 (one export-environment artifact, `metamorphosis`) |
| Python files that regenerate or read the data | 4 exporters + 7 readers/writers (section 4b) |

**Decisions that need Pedro**

1. Take the three fixes: tie scope (`1e55629`), lane respawn re-ask (`b38f921`), mine path integer id (`6b76f3d`). Until he answers, the tie scope is an expected difference in the shadow.
2. Record the resolved coin and the mine-supply order in the replay header (or accept that the shadow harness supplies them from the game state).
3. Pin `PYTHONHASHSEED` in production, or accept that mine-path order is compared as a set.
4. Rules-version numbering: the Rust no longer claims 12, so production is free to use it. The Rust must follow production's next version when it appears.
5. The data freeze date, and who ports a production hero or card change after it (Pedro keeps writing heroes in Python).
6. ~~Re-fetch `upstream/main` before the shadow.~~ Done 09/12: GitHub's `main` is still `0f9f937`. Re-check right before the shadow starts.
7. Whether he wants the NebKher laugh without a question in production (it is Jonathan's ruling; the fork only).

**Decisions that need Jonathan (found while doing this)**

1. Bot-only filters: a per-game option in the engine, or a separate branch (undecided in the brief).
2. Old production logs and in-flight games at cutover: keep a CPython imitation for headers with `tie_breaker_team: null`, or migrate the headers first.
3. Re-record the fork-recorded fixtures against production rules once the narrowing leaves the rules.
4. Whether `tests/effect_arms.rs` and `ganchos.json` are frozen or retired with the exporters.
