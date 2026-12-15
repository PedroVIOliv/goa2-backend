# Python sweep (F15)

> Version 8 · 13/12/2026 · overrides' `add_effect` accepts what production accepts, but for four things (item 3 of "Still to port" and section (ii) below): free ids, a source, subject, origin, barrier origin or attacker that is no unit (`"system"`), `finishing_steps` (`restore_card_initiative` only), `granted_passive_effect_id`, `passive_uses_this_turn` and any `created_at_turn`; fixtures `free-effects` and `passive-grants`.
>
> Version 7 · 09/12/2026 · batch E (`consertos-e`): class 1 from 373 lines in 172 functions to **239 in 132** (the delta of `delta_cobertura.py --de 6 --para 7`, over the new probes: lines that became class 3 by reading or by the clock rig, and the rest executed). Closed, each one recorded in Python and checked request by request in Rust: the admin gate and the unknown things behind it, the replay cursor and its caches, the forged logs, the cleanup loops, the finished game whose save is ruined after the unload, the restart with a full disk, the table's WebSocket (`PING`, `POINTER`, the proposal that expires, the second commit, the history seen by three viewpoints, the rollback) and the log walked decision by decision (`starting_position`, `commit`, `ov_patch`, `pass`). **Two game-path panics removed**: the step-count cap and the `asked with no request` check of `engine/mod.rs` are now `EngineError`, which goes up through the session (`CommandError::Engine`) to the live game, which restores the snapshot and answers the author with an internal error (REST 500); ruler -1.0% (usual) and -2.5% (`--mesa`) on average, inside the noise (round to round the same binary moves 3 to 6%). No divergence in the rules; three intentional differences of the server added to `comparar_rest.py`. What is left: see "Batch E (version 7)".
>
> Version 6 · 09/12/2026 · batch D (`consertos-d`): class 1 from 445 lines in 185 functions to **373 in 172** (36 became class 3 by reading: `Hex._round` dead, `validate_movement_path`, `_entity_team`, `CountCardsStep`, `RazzleMirroredPushStep.resolve`; 36 were executed by the new games, counted by `delta_cobertura.py --de 5 --para 6`). Closed: the server's disk (finished game unloaded and restarted, damaged save, folder with no permission, full disk: `tools/servidor/disco.py`, 0 differences outside the list after **1 fix**: the game created on a disk without writing), the mine and the malformed answer of Razzle's mirrored push (`situacoes-razzle`) and the `minimum_result` floor (`efeitos-piso`). What is left: see "Batch D (version 6)".
>
> Version 5 · 09/12/2026 · batch C (`consertos-c`): class 1 from 564 lines in 196 functions to **445 in 185** (the count is version 4's minus what the 12 new staged games and the cleanup probe executed, by `tools/varredura/delta_cobertura.py`; the rest of the coverage was not measured again). Closed, each one with a game recorded in Python and checked decision by decision in Rust: Razzle's `can_repeat_action`, `_clear_to_pending_combat`, `_resolve_lane_bound` (the limbo of a minion of another lane is left out), the server's cleanup by age (28 situations, Python against Rust), the malformed answers to `SELECT_NUMBER`, `SELECT_UNIT`, `SELECT_CARD` and `SELECT_HEX` and the effects' `affects`. **Two divergences found and fixed**: `sweep_at` kept the log of the not-opened and idle game (the "idle" rule ran before the "not opened" one; `server/src/registry.rs`, test `server/tests/limpeza.rs`), and Rust refused the number that Python's `int()` accepts (`true`, `1.5`, `2.0`, `" 1 "`; `src/engine/session.rs`, fixtures `torta-numero-*`). 445 lines remain in small, scattered branches (the list is in "Batch C (version 5)").
>
> Version 4 · 09/12/2026 · final sweep (`varredura-final`): inventory and coverage redone with **all** the fixtures (212 runs, with the `situacoes-*` and the `efeitos-completos`), the hunt on the 6 maps (600 of 600 without a failure) and all the probes of `tools/servidor/` (executed lines 87.0% -> **89.0%**; class 1 from 1,135 -> **564** lines); each class 1 function gained a written verdict (reachable without proof, guard or unreachable in version 12); the "effect without an arm" test (`tests/effect_arms.rs`) found 5 arms that were missing, and the `clear` with no one acting on the board, reachable by override, stopped aborting; a pass of malformed input through WebSocket and REST against the live Rust, with no difference outside the list, and Python's defect 8 (`docs/defeitos-do-python.md`). What is left to port is only Jonathan's decision (see "Final verdict").
>
> Version 3 · 08/12/2026 · fixes batch B (`consertos-b`): "Still to port" 2, 4, 6, 7 and 8 resolved (CORS, the ten REST move routes and their clock, the log self-verification, the old bug reports, `GOA2_LOG_LEVEL`; `/docs`, `/redoc` and `/openapi.json` are left out on purpose) and items 9 to 12 of "Unchecked rule" checked against Python (restart, clock, rebuilding the log, `PING`). One divergence found and fixed: the replay view of a timed game lost the `time_control`; another in `Session::advance_none` (the open request lost its `request_id`).
>
> Version 2 · 08/12/2026 · fixes batch A (`consertos-a`): items 1 to 3 and 5 to 8 of "Unchecked rule" gained a game recorded in Python and checked decision by decision (five `situacoes-*` fixtures, plus the server's `efeitos-completos`), with no rule divergence; item 4 was not reached; "Still to port" 3 and 9 resolved (`add_effect` with the whole `ActiveEffect`, `BASIC_ACTION_STAT_BONUS` and the `UPGRADE_PHASE` with no options). Version 1: inventory of `src/goa2/` against Rust (types, effects, API, symbols, rules versions), rule-line coverage by the fixtures, by the hunt and by the server probes, and the three pending items checked.

A survey of what the reference Python (`ludoroo-ai`, `src/goa2/`) does and Rust does not yet, and of what Rust does without ever having been compared with Python. The method and the scripts are below; the verdict of each row of the tables is in `tools/varredura/julgamentos.py`. Version 1 changed nothing in `src/`, `server/src/`, `tests/` or the fixtures; version 2 touched the engine (`src/engine/`, `src/effects/`), `tests/` and the fixtures (items struck through below); version 5 touched `server/src/registry.rs` (the order of `sweep_at`'s rules) and `src/engine/session.rs` (`selection_from_json`: the number like `int()`), `tests/`, `server/tests/` and `tools/`, and did not touch the hot path; version 4 touched `src/effects/arien.rs`, `src/effects/wuk.rs` and `src/engine/steps/cards.rs` (the `clear`), `tests/` and `tools/`, and did not touch the hot path (`run_stack`/`process_stack*`).

## Summary

| What | Number |
|---|---|
| Rule `Enum` values (33 types) | 435, **410 with a pair in Rust**; the 25 without a pair are 9 of `InputRequestType`, 9 of `StepType`, 3 of `ResolutionStep` and 4 of `CardKnowledgeStatus`: none is reachable in the game (dead, AI-only, Cordelia-only or legacy) |
| Card effects (`effect_id`) | 618; **597 with text in Rust's hook**; the 21 without are 18 of Cordelia (beta) and 3 of the `rogue` test hero |
| REST routes | 42 in Python: **42 have an owner in Rust** (the 10 REST move routes came in `consertos-b`: `GET /games/{id}`, `ready`, `cards`, `uncommit`, `pass`, `planning-done`, `input`, `advance`, `rollback`, `cheats/gold`, in `server/src/rest_game.rs`; FastAPI's `/docs`, `/redoc` and `/openapi.json` do not count and are left out on purpose). The 2 WebSocket routes, all the message types and all the request fields have an owner; Rust has no route that Python does not have |
| Symbols of `src/goa2/` (modules, classes, functions, methods) | 1,854: **1,666 (a) ported**, **0 (b) still to port** (there were 12 in version 1: the 10 REST move routes, their clock and `_result_to_response`, ported in `consertos-b`; version 1 counted 1,652 (a), 12 (b), 167 (c), 23 (d)), **165 (c) left out on purpose** (beta, AI, tool, legacy, Python's save format), **23 (d) dead in Python** |
| `not_ported!` in Rust | 30 points (31 in version 3, 33 in version 1: the 2 reachable by a rare path left in version 2 and the one of the `clear` with no one acting in version 4). The 7 of `src/effects/mod.rs` with "effect {id}: ..." are the "effect without an arm" branch: **checked in version 4** (`tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and fails if any lands there). The other 23 have one row each in "Generated tables": program invariant (whoever is not a hero, token or tile off the board, wrong type in the context), checked embedded data, or the case of the `HEX` `MultiSelectStep`, which no card builds; none is reachable by WebSocket, REST, override or replay log |
| Rules versions | Python keeps 12 (28 read points); Rust only plays 12 (a log of a lower version gives `ReplayError::Rules`) |
| Rule lines (`engine/`, `domain/`, the heroes' `scripts/`, `server/`, `draft/`) | 23,109 (the same as version 1); **today 20,563 executed (89.0%)**, against 20,105 (87.0%) in version 1, by 212 fixture runs (119 in version 1), 1,200 games of the hunt (6 maps) and all the server probes |
| Unexecuted lines | **today 2,546** (3,004 in version 1): **class 1, reachable rule never exercised: 239** (373 in version 6, 445 in version 5, 564 in version 4, 1,135 in version 1; the division by subject below is version 4's: engine 276, `engine/persistence.py` 11, domain 41, heroes 9, draft 1, server 226: restart and cleanup 91, REST move 10, others 125); **class 2, beta: 61** (54); **class 3, guard, dead or unreachable in version 12: 1,613** (1,549; 1,231 in whole functions and 382 in guard lines inside live functions); **class 4, tool or AI only: 308** (266; the difference is mostly `replay_game`, `load_clock_telemetry` and the log self-verification, which version 4 judged a tool) |
| Hero lines (`scripts/`, 4,571) | **4,439 executed (97.1%)**, the same as version 1; the 132 without execution are today 9 of class 1 (in 9 functions, before 28 in 16), 20 of Cordelia, 96 in dead code, legacy, unreachable in version 12 or guard (62 and 17 in version 1, plus what this round's reading took out of class 1) and 7 AI-only |

In version 4 (`varredura-final`) the coverage was **measured again from scratch** (inventory with `--cobertura`, 212 fixture runs, the hunt of 600 runs, the server probes in all the groups: session with the malformed answers, draft, the three bot scenarios, replays, limit, REST (with and without a clock), restart, CORS, game close and the routes that come up without a server). In net count: 458 more lines executed (the `situacoes-*` and `efeitos-completos` fixtures of versions 2 and 3 and the REST, restart and clock probes of version 3, which had never been measured) and 113 lines that left class 1 by the function-by-function reading of this round (7 to beta, 64 to guard or unreachable in version 12, 42 to tool); 458 + 113 = 571, the drop of class 1 (1,135 -> 564).

The hunt (600 runs, two seeds each, `--seed-base 900`, 200 games per map) ended without a failure. The most important finding is item 1 of "Still to port": the `master` frontend answers the number questions with the id as **text**, and Rust only accepts the **number** (the proof is in "Pending items checked").

## Still to port

In order of what a group meets first in a normal game. Size: small (less than a day), medium (a few days), large (a whole slice).

| # | What is missing | Size | In Python |
|---|---|---|---|
| 1 | ~~**Number answer as text**~~ **(resolved at the sweep's merge: `selection_from_json` reads the text like Python, `int()` in `SELECT_NUMBER` and exact text on the mines path; test `numbers_answered_as_text_replay_the_same`)** (`Sel::Int`). The frontend sends `"2"` and Rust refuses it (`InvalidSelection`); it breaks every card that asks for a number (Dodger, Cutter, Ignatia, Emmitt, Trinkets, Mortimer, Hanu, Rowenna, Mrak), Min's mines path and Razzle's mirror. Detail and proof in "Pending items checked", (i) | small | `engine/steps/selection.py:372`, `engine/steps/movement.py:696`, `engine/steps/pieces.py:283` |
| 2 | ~~**Optional CORS** (`GOA2_CORS_ORIGINS`, `GOA2_CORS_ORIGIN_REGEX`)~~ **(resolved in `consertos-b`: `server/src/cors.rs`, an axum layer with no new library (neither `tower-http` nor `regex`): origins by list or `*`, Python's regular expression (`fullmatch`) in a subset (literals, `.`, `[...]`, `\d \w \s`, groups, `|`, `* + ? {m,n}`) that runs in linear time and refuses on startup what it does not read, `Vary: Origin`, preflight with `Access-Control-Allow-Methods`, `-Headers` and `Max-Age` like Starlette. Checked by `tools/servidor/sonda_cors.py` (the same script on both servers, 271 equal lines: origin from the list, from the expression and from outside, preflight with and without a method, with requested headers and with `Access-Control-Request-Private-Network`) and by `server/tests/http.rs`)** | small | `server/app.py:186` |
| 3 | ~~**Overrides' `add_effect` with the whole `ActiveEffect`**~~ **(resolved in `consertos-a`: `src/engine/overrides.rs` builds the engine's `ActiveEffect` with `token_id`, `barrier_origin_id`, `marker_type`, `named_color`, `scope.origin_hex`, `scope.direction`, the `line`, `zone` and other shapes, `split_axis`/`split_value` and `isolated_hex`, and the id `eff_e_<number>`; `BASIC_ACTION_STAT_BONUS` now enters the value calculation (`rules::computed_stat_card`, `basic_action_bonus`) instead of aborting. The item said the override should refuse it, but Python does not refuse it (it applies the bonus), so the right thing was to port it. Checked against Python by the `efeitos-completos` fixture (`tools/servidor/gravar_overrides.py`, game `efeitos_completos`) in `server/tests/overrides.rs::full_effect_overrides_match_python`. Extended on 13/12/2026 (version 8): a free `id`, a source, subject, origin, barrier origin or attacker that is no unit (`"system"`), `finishing_steps` (the JSON step reader in `src/engine/steps/json.rs`, with `restore_card_initiative`), `granted_passive_effect_id` (the third source of `CheckPassiveAbilitiesStep` and the provider of `OfferPassiveStep`/`MarkPassiveUsedStep` ported), `passive_uses_this_turn` and any `created_at_turn` are accepted too; what is still refused is listed in "(ii)" below. Checked by the `free-effects` and `passive-grants` fixtures in `server/tests/overrides.rs`)** | medium | `engine/overrides.py:647` |
| 4 | ~~**The 10 REST move routes** (and their clock, `timed_rest_mutation`)~~ **(resolved in `consertos-b`: `server/src/rest_game.rs` and `server/src/live/rest_side.rs`, through the same transaction (`Live::transact`) as the WebSocket commands; see 3.3 of `docs/pesquisa/servidor-rust.md`. Checked by `tools/servidor/gravar_rest.py` + `comparar_rest.py` against Python: 501 requests (each route with no token, with a bad token, from another game, from a spectator, from a game that does not exist, 17 malformed bodies, and a game answered only through REST with `rollback`, `advance` and `uncommit`) and 381 with `--relogio`, 0 differences outside the list (only the `ctx.error` text of `json_invalid`, which comes from each side's JSON library); and by `server/tests/rest_game.rs`. `Session::advance_none` is the only piece of `src/` that the batch touched, and the probe found a divergence in it: the request that stays open after the `advance` has to keep the `request_id`)** | medium | `server/routes_games.py:167-556` |
| 5 | **Rules versions 1 to 11** (**open**: Jonathan will raise whether there are old replays or links to keep; recorded in section 7 of `docs/pesquisa/servidor-rust.md`): 28 code points in 12 gates (table below). A replay, link or saved game recorded with a lower version does not open in Rust. Only worth it if there is an old log to keep | large | `domain/rules_version.py` and the table's points |
| 6 | ~~**Log self-verification at the end of the game** (`verify_replay` and `GOA2_VERIFY_REPLAYS`)~~ **(resolved in `consertos-b`: `server/src/verify.rs` and `Registry::verify`, on by default, `GOA2_VERIFY_REPLAYS=0` turns it off; the same lines as Python (`Replay verified for game <id> (<n> decisions)`, `Replay for game <id> does NOT reconstruct: failed at decision <i> of <n>: ...`). Checked by `server/tests/share.rs` (the game ends, the log checks out and the verified counter rises) and by `verify.rs`'s unit test)** | small | `server/replay.py:519`, `:602` |
| 7 | ~~**Normalize bug reports of old versions** (without `decision_index_version`)~~ **(resolved in `consertos-b`: `server/src/bugs.rs`, `normalize` and `translate_legacy_index`, like `_normalize_decision_index`: the index that was a count of log lines becomes the cursor position, on reading. Checked by `bugs::tests::a_legacy_report_gets_the_cursor_index_of_its_log_prefix`)** | small | `server/bug_reports.py:93` |
| 8 | ~~FastAPI's `/docs`, `/redoc` and `/openapi.json` and `GOA2_LOG_LEVEL`~~ **(resolved in `consertos-b`: `GOA2_LOG_LEVEL` is in `server/src/logging.rs` (the names of Python's `logging`, in any case; any other text does not let the server start); `/docs`, `/redoc` and `/openapi.json` do **not** come in, and are in section 7 of `docs/pesquisa/servidor-rust.md` as an intentional difference: the frontend does not use them and generating the schema of all the routes is disproportionate)** | small | `server/app.py:154`, `:149` |
| 9 | ~~Two `not_ported!` reachable outside a card~~ **(resolved in `consertos-a`: `BASIC_ACTION_STAT_BONUS` is ported, item 3; the `UPGRADE_PHASE` with no options, every pending hero with only a level III card, now asks with the empty list like Python and the answer of a card, from someone who does not owe it or senseless makes the request come out again, instead of aborting. Checked by `server/tests/overrides.rs::upgrade_without_options_matches_python` (game `melhoria_sem_opcoes` of `tools/servidor/gravar_overrides.py`: only an override builds the case))** | small | `engine/steps/phases.py` (upgrade phase), `engine/stats.py:259` |

The purge of replays by age (`cleanup_old_replays`, `server/replay.py:838`) already exists in Rust (`Registry::sweep_at`, `server/src/registry.rs`, with `GOA2_REPLAY_TTL_DAYS` and the exception of a live game, an open report and a link): the "Left out" list of `docs/pesquisa/servidor-rust.md` (section 8, F12) is out of date on that point. Python never executed that cleanup in version 4's probes (14 class 1 lines, item 9 of "Unchecked rule"); version 5 compared it (`gravar_limpeza.py`, `server/tests/limpeza.rs`) and fixed the order of the rules (the not-opened and idle game loses its log). Intentional differences that the test knows: Rust does not delete the log of a game that still exists only by the replay TTL (the log is its storage), `GOA2_GAME_TTL_DAYS=0` turns the deadline off in Rust (Python removes everything) and an invalid TTL in the environment keeps the server from starting (Python falls back to the default).

Left out on purpose, not counted as missing: Cordelia (beta, 18 effects and 61 lines), the `rogue` test hero, the AI (`automata/`, `server/bots.py`, `bounded_compute.py`, `workers.py`, `bot_factory.py`, owned in `docs/pesquisa/bot-no-rust.md`), the state save in JSON (`engine/persistence.py`, Rust keeps the log), the `GameLogger`'s `<id>.json` list of events and the migration of links and reports from old Python versions.

### Final verdict (version 4)

**What is left to port: only Jonathan's decision.** No row of the "Still to port" table is open for lack of work: items 1 to 4 and 6 to 9 are resolved (struck through), and the inventory gives 0 (b) symbols, 42 of 42 routes with an owner, all the messages and request fields with an owner and 597 of 618 effects with text (the 21 without are 18 of Cordelia and 3 of the test hero). What remains:

1. **Rules versions 1 to 11** (item 5), open: Jonathan will raise whether there is an old replay or link to keep.
2. **4x4 and 5x5 draft**, held by Jonathan's decision (the sweep did not touch it).
3. **Search bots** (the AI in `automata/`, `server/bots.py`, `bounded_compute.py`, `workers.py`, `bot_factory.py`), in progress, owned in `docs/pesquisa/bot-no-rust.md`.
4. **Cordelia** (beta) comes in when it is officially released.

**What remains unchecked against Python, and why** (none of it fails by a known rule; it is what no recording reached):

- **239 class 1 lines in 132 functions** (373 in 172 in version 6, 445 in 185 in version 5, 564 in 196 in version 4; the "Class 1" table in "Generated tables" lists each function with its size and note; the "Class 1 left over" section below groups by size and by subject). Each one has a written verdict in `tools/varredura/julgamentos.py`, none is left as a "candidate with no verdict" (class `1?` has 0). It is reachable rule that asks for a new staged game in Python (`tools/conferencia/gravar_situacoes.py`) or a new server probe; version 4 closed none and **version 5 closed 119 lines** (the list is of small, scattered branches, most functions with 1 or 2 lines, and each close asks for a new scenario recorded in Python and redone in Rust).
- **Server: 226 lines** (restart and cleanup by age 91, REST move 10, the rest 125): unloading a finished game from memory, cleanup by age (`cleanup_stale_games`, `cleanup_old_replays`, `GOA2_GAME_TTL_DAYS`), orphan logs, disk errors and the admin token (`require_admin` runs with the token on; the probes use `GOA2_REPLAY_API=1`, and Rust checks the token in `server/tests/share.rs`). The cleanup by age was **compared in version 5** (`tools/servidor/gravar_limpeza.py` against `server/tests/limpeza.rs`, 28 situations: not-opened game, idle, finished, pinned by a report or link, with a spectator, orphan log, zero TTL) and found a divergence, fixed; what remains on the server is the unloading from memory with no deadline (`unload_idle_finished_games` 323, 331, 338, 340), the restart with an already finished game and disk errors.
- **Rust's coverage: left out.** `cargo llvm-cov` is not installed on this machine and the work rule is not to download anything; the tables say what Python does with no pair in Rust, not what Rust executes without having been checked.
- **Line coverage, not branch or value coverage**, and logs of old rules versions (1 to 11), which every recording avoids (section "What the sweep did not look at").

## Unchecked rule

What Python executes and **no** recording, hunt or probe exercised, and what Rust does that Python never saw. In order of what a group meets first. The size is that of the work to check it (a fixture or staged game, or a new probe).

| # | What | Lines | Size | How to reach it |
|---|---|---|---|---|
| 1 | ~~**Tali's Totem protecting a minion**~~ **(checked in `consertos-a`: `situacoes-protecao`, games `totem-salva-lacaio` (the Totem leaves in the minion's place, `MINION_PROTECTED` and equal views) and `protecao-por-descarte` (the protector skips the offer, lines 902-903, and answers with a card that was not offered, line 911, with `crooked`); Rust matched on the first try. No execution, only guard: 788, 825, 830, 833, 839 (vanished minion, hero with no token, token that is not a token or off the board))** | 13 | small | `engine/steps/combat.py:788, 825-844, 902-911` (`CheckMinionProtectionStep.resolve`): Tali with the Totem on the table and an attack on an allied minion in range |
| 2 | ~~**Push with mines**~~ **(checked in `consertos-a`: `situacoes-movimento`, game `empurrao-com-minas`, the 13 lines (1306-1309, 1356-1362, 1366-1368) executed in Python and Rust matched on the first try, with the push cut by the mine at the end of the path and the enemy mine in the middle)** | 13 | small | `engine/steps/movement.py:1206-1368` (`PushUnitStep.resolve`, especially 1306-1309 and 1356-1362): pushing a unit along a line with a mine |
| 3 | ~~**Forced defense that plays the card's movement**~~ **(checked only what Python v12 reaches, in `consertos-a`: `situacoes-acao`, game `defesa-forcada-impedida` (a movement `TARGET_PREVENTION` effect stops the defender; lines 1853-1854); Rust matched on the first try. No execution and no way to reach: 1822 (the stack loop skips the step before `resolve`), 1831 and 1840-1845 (guards), 1877-1883 and `_build_primary_movement_steps` 1964-1982 (legacy, `rules_version` below `SHARED_ACTION_LIFECYCLE`, which nobody plays))** | 18 | small | `engine/steps/movement.py:1822-1982` (`ForceDefenseCardMovementStep`): an effect that forces the defense with a movement card |
| 4 | **Action that aborts with a combat already on the stack** (the stack is cleared up to the `ResolveCombatStep`) **(not reached in `consertos-a`: it needs a primary defense card with a mandatory step with no guard that has no candidate; the search found none (Emmitt's `unstable_timeline` only runs with a flag on and Min's defenses with the smoke bomb have a guard). Rust has the cleanup (`clear_to_pending_combat`, `src/engine/mod.rs`) and remains unchecked against Python)** | 8 | medium | `engine/handler.py:154-172` (`_clear_to_pending_combat`) |
| 5 | ~~**Hero passives and ultimates that no game reached**~~ **(checked in `consertos-a`, `situacoes-ultimatos`: `ultimato-tigerclaw` (`cloak_and_daggers` redoing the `blink_strike` and the `blend_into_shadows`), `ultimato-snorri` (`_find_card_owner`, lines 75-84) and `ultimato-min` (`flurry_of_blows` with `fast_as_lightning`); Rust matched on the first try. No execution, only guard or legacy: Tali `should_offer_passive` 651 (guard) and 663-676 (`rules_version` below `TARGET_DEFEAT_LOG`); Takahide `on_ultimate_unlocked` 679, 687, 689-690, 692 (unreachable: the end of the round returns the cards before leveling up); Tigerclaw 1043, 1048, 1054, 1069, 1079-1080, 1089, 1109, 1111; Min 863, 868, 874, 882, 884, 887, 892; Snorri 80, 85, 86)** | 28 | small | `tools/conferencia/gravar_cobertura.py <Hero>` with more candidates, or a staged game |
| 6 | ~~**Repeating the action with an effect that prevents the repeat, and the hero with no piece of its own (Razzle, `piece_supply > 0`)**~~ **(checked the effect that prevents it, in `consertos-a`: `situacoes-acao`, game `repeticao-proibida` (Dodger's Enfeeblement against Arien; lines 213, 215, 216, 224); Rust matched on the first try. Razzle was not reached: 210 and 234-254 ask for `can_repeat_action` for the hero of several pieces, and no card that repeats an action (Min, Tigerclaw and the other `MayRepeat*Step`s) is Razzle's; Rust's `can_repeat_action_pieces` (`src/engine/steps/utility.rs`) remains unchecked)** | 19 | small | `engine/validation_actions.py:210-216, 224, 234-254` (`can_repeat_action`) |
| 7 | ~~**Topology with `LINE` and `ZONE` shape**~~ **(checked in `consertos-a` through the server: the `efeitos-completos` fixture (`add_effect` with line, zone, point, radius and adjacent scope, and the two topologies `topology_split` and `topology_isolation`) executes 320, 322-326, 328-330, 332-336, 338, 341-343 of `hex_in_scope` and 253-254 of `get_traversable_neighbors`; Rust matched after accepting the whole effect (item 3 of "Still to port"). No execution: 250-252 (the `else` with no `validator`, which never happens), 255 (an obstacle tile that is the destination) and 345 (the end of the function, after all the shapes))** | 11 | medium | `engine/topology.py:250-255, 320-345` (`get_traversable_neighbors`, `hex_in_scope`): NebKher with a line- or zone-scope effect |
| 8 | ~~**Respawn with a malformed answer or outside the offered tiles**~~ (the request is made again), clean token from the respawn tile and minion respawn with no stock in the lane **(checked what Python v12 reaches, in `consertos-a`: `situacoes-respawn`, games `respawn-torto` (hero with tokens on all the spawn tiles, so the request offers the nearest empty tiles, 1040-1048; the answer is a tile not offered, 1078-1079) and `necromancia-torta` (Dodger's Necromancy, `RespawnMinionAtHexStep` tied to the lane; the tile not offered asks again, 1340-1341); Rust matched on the first try. Not reached: 1034 and 1084-1088 (legacy: before version 11 the token did not block the tile and was cleared on respawn; in 12 it blocks and is never cleared), 1051-1052 (no empty tile even by the search), 1072-1073 (tile with fields that do not build a `Hex`), 1100-1101 (Razzle) and the minion respawn with no stock in the lane (`_resolve_lane_bound` 1345-1346, 1364-1367, 1373-1376: it asks for a two-lane map with the minion of another lane in limbo, which was not built))** | 13 | small | `engine/steps/combat.py:1034, 1051-1088, 1323-1376` (`RespawnHeroStep.resolve`, `RespawnMinionAtHexStep._resolve_lane_bound`); line 1034 is of the legacy path (`rules_version` below 11) |
| 9 | ~~**Server restart with a game in progress** (registry, save, cleanup by age)~~ **(checked in `consertos-b` against Python, 0 differences: `tools/servidor/reiniciar.py` plays through REST, kills the server (SIGKILL in planning with a committed card, with an open request and with the undo, and SIGTERM in the middle of a request) and brings it up again in the same folder, recording the three views of each point (the two players and the spectator) before and after; `comparar_rest.py` compares the two servers (134 requests, and 136 with `--relogio`) and the decision log left at the end is equal line by line (without the time and the engine). The only accepted difference: Rust keeps the open request's `request_id` across the restart and Python draws another (`resume_timers`), recorded as `corpo.mesmo_request_id` in section 7)** | 203 | large | `server/registry.py`, `engine/persistence.py`, `server/app.py` |
| 10 | ~~**Clock: resuming the count, blowing the planning deadline, stopping the clock at the end of the game**~~ **(checked in `consertos-b`: (a) **resuming**: `reiniciar.py --relogio` leaves the server dead for 5 s (more than the comparator's tolerance) and both, Python and Rust, come back with the clock where it stopped, without counting the dead time, with the same `active`, `ready_hero_ids` and each player's allocations; (b) **end of the game**: `gravar_rest.py --relogio --tipo QUICK 4000` plays a whole game through REST (1136 rounds of moves, 3917 requests), the clock becomes `FINISHED`, `active` becomes null, and the refusals after the end (`cards`, `pass`, `cheats/gold` with 409, `rollback` 400, `advance` 200) come out equal on both, 0 differences (the clock's times with a 120 s tolerance, maximum distance seen 26 s: Python is slower and the times move with the duration of each recording); (c) **blowing the deadline**: the automatic decision of the resolution deadline (`HOLD`) was already checked by the session's `--relogio` probe (`timer_timeout` in the log, rebuilt in (11)); the **planning** deadline draws the card with `random.SystemRandom()` (not reproducible between two servers), so only its rules are checked, decision by decision, by F6's `relogio-*` fixtures; the `pass` branch of the planning deadline with an empty hand cannot happen in the game (the hand does not empty in planning) and was left with no probe)** | 37 | medium | `server/time_control.py`, `domain/time_control.py:166` |
| 11 | ~~**Rebuilding the log with a `starting_position`, `pass`, `finish_planning`, `uncommit`, `rollback`, `timer_timeout`, `ov_patch`, `ov_unstick`, `cheat_gold` decision**~~ **(checked in `consertos-b`: `comparar_replays.py --so-estado --passo 1` opens each position of `/replays/{id}/state` on both servers with the same log, recorded by Python, and the views come out equal, 0 differences, in three logs. (a) `gravar_sessao.py --prejogo --varia --rollback-a-cada 7 --overrides-em 60 --rewind-em 90`: `starting_position` (4), `commit`, `cheat_gold` (3), `finish_planning` (2), `uncommit` (2), `input`, `rollback` (7), `ov_patch` (16), `ov_unstick` (3); (b) `--relogio --varia`: `timer_timeout` (2), with the `clock` and `clock_turn` lines that the replay ignores; (c) `--passa` (new): the first hero's hand goes to the discard by overrides and he passes the turn, `pass`. Divergence found and fixed: the view of a timed game's replay carries the `time_control` (the rules, for inspection) and null `clock`, like Python's `build_session_from_setup`; Rust carried a null `time_control` (`replays::state_body` receives the header's `time_control`; the test `a_replay_of_a_timed_game_shows_its_time_control_and_no_clock` fails without that). The sharing (`/shared/{token}/state`) uses the same function)** | 25 | medium | `server/replay.py:753-830` (`_apply_decision`) |
| 12 | ~~**`PING` with a card target in the `EXTRA`, `ULTIMATE`, `PLAYED`, `DISCARD` and `CAST` zones and the malformed-target errors**~~ **(checked in `consertos-b` against Python: `gravar_sessao.py --sala` gained 61 `PING` targets (the six zones of both teams, good and bad indexes, malformed zone and hero, tiles off the map, with the wrong sum, without `s`, decimal, boolean and huge ones), each in a new connection because of the frequency limit, and `--razzle` repeats with Razzle (the cast spell and the second card) against Brogan; 0 differences outside the list. The list has only three differences in the error text (the type and who receives it match): Pydantic's `ValidationError` for a hex with the wrong sum, and the integer beyond 64 bits in a tile and in an index (section 7). `server/tests/ping.rs` gained the test with Razzle)** | 23 | small | `server/ws.py:112-173` |

On Rust's side that Python never saw (the differences that the comparator excludes on purpose; each one is already in lists (a) to (h) of `docs/pesquisa/servidor-rust.md`, section 7): 22 `GOA2_*` variables that only Rust reads (by text search: `GOA2_MAX_*`, `GOA2_UNDO`, `GOA2_REPLAY*`, `GOA2_TEXT_LOG*`, `GOA2_COMMAND_QUEUE`, `GOA2_OUT_QUEUE`, `GOA2_BOT_PACE_MS`...), the new caps (64 drafts, 5,000 reports, 10,000 replays in the list, 64 KiB per report), the close codes 4001 to 4003 and the cap of messages per second on the WebSocket, the game isolation by `catch_unwind`, the compact model's limits (gold up to 65,535, life and wave up to 255) and the `not_ported!`s. Rust's coverage (a line of Rust that no fixture executes) was left out: `cargo llvm-cov` is not installed on this machine and the work rule is not to download anything.

## Pending items checked

**(i) `Sel::Int` in Min's mines path choice: confirmed, and worse than the item said (resolved, see item 1 of the "still to port" list).** The `master` frontend (`goa2-frontend`, `src/components/ui/OptionPicker.tsx:133` and `src/components/board3d/hud/PickerDock.tsx:79`) answers every `SELECT_OPTION` and `SELECT_NUMBER` with `onSelect(opt.id)`, that is, the **option's id as text** (`"0"`, `"1"`, `"2"`), and `useGameSocket.ts` sends it without converting. Python accepts it: `SelectStep` with `TargetType.NUMBER` does `int(selection)` (`engine/steps/selection.py:372-378`) and `MinePathChoiceStep` does `str(selection)` and compares it with the index (`engine/steps/movement.py:696-704`; the code's comment says "clients submit the id string itself"). Rust **refuses** it: `selection_from_json` (`src/engine/session.rs:1134`) compares the JSON with each option's `selection_json`, which for `Sel::Int(n)` is the **number** `n`, and the text `"2"` falls into the text branches (choice, action, color, rune, entity id, card id), none matches, and the answer becomes `InvalidSelection`. Checked by running the engine (`SelectNumber` request with the options `[Int(1), Int(2)]`): `2` returns `Some(Int(2))`, `"2"` and `2.0` return `None`. The recordings and the probes never caught this because they send Python's `selection_value(option)` (the integer). It reaches every card that asks for a number: Dodger, Cutter, Ignatia, Emmitt, Trinkets, Mortimer, Hanu, Rowenna and Mrak (`OfferRockUltimate`), plus Min's mines path and the distance of Razzle's mirror (`pieces.rs`). Fix (small, not done here): in `selection_from_json`, if the request has `Sel::Int` options and the answer is text that reads as an integer (or a number with a zero decimal part), accept the option of the same value, like Python's `int()`.

**(ii) Overrides' `add_effect`: what is missing relative to Python** (`engine/overrides.py:647`, `ActiveEffect.model_validate(args.effect)` accepts the whole model of `domain/models/effect.py`). Rust (`src/engine/overrides.rs`, `effect_from_payload`) builds the engine's `ActiveEffect` and **refuses with `invalid_args`** what production refuses (a value of the wrong type or outside its enum, a tile that does not close the sum, a step Pydantic cannot read; the text of Pydantic's message cannot be reproduced, the code and the prefix `Invalid effect payload:` are) and, with the same code and the text `... is not supported by this server`, what it does not hold yet:

| Production accepts | Rust |
| --- | --- |
| `created_at_round` outside 0..65535 (a round is never past 40) | refused: the field is a `u16` |
| `source_card_id` of a card that does not exist | refused: `ActiveEffect::source_card` is a `CardId` and the engine indexes `game.cards` with it in many places |
| `token_id` of a unit that does not exist | refused: an effect tied to a token is removed with it, and the token's lookups index `entities` |
| `split_axis` outside `q`, `r` and `s` (the field is free text in Python) | refused: `Axis` is an enum; the effect is inert in Python unless it is `TOPOLOGY_ISOLATION` |
| a `finishing_steps` step of any of the 135 other types of Python's union, an `original_initiative` of 128 or more, a step with `pending_input` or a context key the engine has no name for | refused; the 136 tags of the union are listed in `src/engine/steps/json.rs` and a tag outside it answers as Python does (`invalid_args`); a card id the game does not have becomes a step that does nothing, as in Python |
| `granted_passive_effect_id` of an effect of a hero not ported (Cordelia's `jinx`, beta) | refused: there are no steps to offer; one that no hero registered (or an empty text) is accepted and grants nothing, as in Python |

What is accepted now (13/12/2026): a free `id` (`fix_ignatia_init_restore`, `eff_e_007`, the empty text...: the text is kept in a box (`EffectExtra`) that only an effect of an override has, under an internal id from `0x8000` up; the view, the events and the duplicate check use the text); `source_id`, `subject_id`, `scope.origin_id`, `barrier_origin_id` and `except_attacker_ids` that are no unit of the game (`"system"`): the engine's `FOREIGN` entity id, past every index, which `position`, `tile_of`, `kind_of`, `hero_of`, `team_of`, `owner_entity` and `is_hero_unit` answer "nobody" for, as Python's `get_entity` does for an unknown id (an unknown source matches only `ALL_UNITS` in the value filter; the origin text of `scope.origin_id` is kept to show it in the view; the acting `FOREIGN`, while its closing steps run, shows as `"system"` in `current_actor_id` and in the events, whatever text the source had); any `created_at_turn` (kept in an `i16` clamped to +-1000: a turn is 1 to 4, so past it every value acts the same, and `-3`, `-1`, `0`, `300` and `2**40` were each recorded); `finishing_steps` (`restore_card_initiative`, which is what the repair of a real game used); `granted_passive_effect_id` and `passive_uses_this_turn`. The box also took `except_attackers` (the 16-byte field it replaces): `ActiveEffect` went from 128 to 120 bytes and the state stayed at 560, and a game without overrides pays nothing (the box is `None`, the third source of the passives is looked for only when some effect has one). An effect of the `BASIC_ACTION_STAT_BONUS` type (only Cordelia creates it) passes in `add_effect` and then aborts the value calculation in a `not_ported!` (`src/engine/rules.rs:234`): the game is isolated, but the override should refuse it.

**Resolved in `consertos-a`** (item 3 of "Still to port"): Rust accepts `token_id`, `barrier_origin_id`, `marker_type`, `named_color`, `scope.origin_hex`, `scope.direction`, the `line` and `zone` shapes, the topology (`split_axis`, `split_value`, `isolated_hex`) and the id `eff_e_<number>`, and started calculating `BASIC_ACTION_STAT_BONUS` like Python (which does not refuse it, unlike what this item supposed). `granted_passive_effect_id`, `passive_uses_this_turn` and `finishing_steps` remained refused then; version 8 (13/12/2026) accepts them, with the free ids, the sources that are no unit and any turn (fixtures `free-effects` and `passive-grants`, `server/tests/overrides.rs`). The proof is the `efeitos-completos` fixture (`server/tests/overrides.rs::full_effect_overrides_match_python`).

**(iii) `RecursionError` in the topology (defect 7).** Nothing new: the hunt (1,200 games on the 6 maps, with NebKher at many tables) ended without a single failure (600 of 600 runs, 0 failed): `topology.py`'s stack overflow did not appear. The defect is rare (1 table in 96 in the hunt that found it: Widget, NebKher and Hanu against Takahide, Emmitt and Bain, `group` player); this sweep did not verify whether that table came up in the draw, only that no run failed. The coverage brings nothing new: the defect's path (`distance`, `are_connected`, `_ignored_for_units`) was executed, and what remains unexecuted in `topology.py` is 9 lines of `hex_in_scope` (the `LINE` and `ZONE` shapes, item 7 of "Unchecked rule"). The defect stays as it is in `docs/defeitos-do-python.md`.

## Class 1 left over (version 4)

After the coverage was redone, each function with an unexecuted reachable rule line was read line by line and received a verdict in `tools/varredura/julgamentos.py` (`NAO_COBERTO`, per function; `PADROES_COBERTURA`, per module, for what stayed as "reachable" on the server). There are three verdicts, written in the "Note" column of the generated table:

- **Reachable, no proof** (class 1): a rule that a game can build and no recording built. It is the list below.
- **Guard** (class 3): a defensive exit (empty return, `raise`, `except`, `continue`, log, malformed environment variable, unreadable file, socket that dropped). Rust has the equivalent in `Result` or in an empty return; none of them changes the rule.
- **Unreachable in version 12** (class 3): old save format (a single `lane`), Pydantic construction validator, JSON serialization of a filter, `rules_version` legacy, function with no caller, a map-specific branch that none of the 6 maps uses, `TargetType.HEX` of `MultiSelectStep`, and what version 3 already proved the end of the round prevents (Takahide's Silver in the discard, the respawn onto a token, the primary movement of the forced defense).

What remains, **564 lines in 196 functions** (the "Class 1" table below lists the 150 largest with the note and the JSON has the rest):

| Size | Functions | Lines | Where |
|---|---|---|---|
| 11 lines or more | 7 | 97 | `server/registry.py` (`unload_idle_finished_games` 17, `remove` 14, `cleanup_stale_games` 14, `_load_unloaded` 12), `server/replay.py::cleanup_old_replays` 14, `engine/validation_actions.py::can_repeat_action` 15 (Razzle), `server/ws.py::game_ws` 11 |
| 6 to 10 lines | 15 | 110 | `Hex._round` 10, `_delete_unjoined_files` 10, `restore_from_save` 10, `routes_games.pass_turn` 9, `_clear_to_pending_combat` 8, `validate_movement_path` 8, `_apply_decision` 7, `_entity_team` 6, `_matches_affects_filter` 6, `CountCardsStep.resolve` 6, `_resolve_lane_bound` 6, `RazzleMirroredPushStep.resolve` 6, `_cleanup_loop` 6, `_get_cursor` 6, `_expire_override` 6 |
| 3 to 5 lines | 57 | 202 | engine 40, domain 5, server 12 |
| 1 or 2 lines | 117 | 155 | engine 62, server 33, domain 12, heroes 9, draft 1 |

By subject: **server 226** (the unloading of a finished game from memory and the cleanup by age, which only run with `GOA2_GAME_TTL_DAYS` and time; `restore_from_save` and `_load_unloaded` of the restart with an already finished game; the `pass` by REST with a clock; the replay, share and bug report route errors for a nonexistent file or index; `game_ws` with a `POINTER` of `target_hero_id` and `zone` and the override's expiry); **engine 276** (the line of sight by fractional hex `Hex._round`, Razzle and the hero of several pieces, `_clear_to_pending_combat`, the `minimum_result` floor, the auras' `affects` filter, the minion of another lane in limbo, the malformed answers that the step asks again); **domain 41** (accesses and conversions of the model that the game does not use in full form: `InputOption.from_value`, `get_base_stat_value`, `swap_cards`); **heroes 9** (Gydion's Wish ultimate, the `defense_invalid` of Min's, Tigerclaw's and Wasp's defenses, Ignatia's `ign_{slot}_v1` variant, Dodger's `_is_empty_for` and Snorri's `RuneSigils`).

**Version 4 did not close any of them.** What is small is scattered (117 functions with 1 or 2 lines) and each close asks for a new scenario recorded in Python (`tools/conferencia/gravar_situacoes.py`) and redone in Rust (`tests/trace.rs`); the ones that are worth the most, in order: Razzle's `can_repeat_action` (the only large game rule, and only by override), `_clear_to_pending_combat` (8 lines, no card builds the case), `_resolve_lane_bound` with two sides of the two-lane map, the `minimum_result` floor of `get_computed_stat` and Python's cleanup by age (to check Rust's `Registry::sweep_at` rule, which has its own test).

## Batch C (version 5)

Fixes batch C (`consertos-c`): close class 1 largest first, each item with a staged game recorded in Python and checked in Rust (`tools/servidor/gravar_overrides.py` plus `server/tests/overrides.rs`, or `gravar_limpeza.py` plus `server/tests/limpeza.rs`). Numbers from `tools/varredura/delta_cobertura.py`: the script discounts from version 4's list the lines that the new games executed (version 4's raw coverage no longer exists); **564 lines in 196 functions become 445 in 185**.

| Item | What was built | Result |
|---|---|---|
| `can_repeat_action` (15 lines) | `repeticao-razzle-negada`, `-livre`, `-sem-pecas`: Bain plays We're Not Done Yet! (put in hand by override) and, at the color guess, an override swaps who acts for Razzle with no piece attached, with a REPEAT_PREVENTION that blocks the three pieces, only the first or none. With the guess wrong, the `ValidateRepeatStep` consults the rule and the "Choose consolation" question only appears if some piece can repeat. The first version (Xargatha with the Cleave) was left with no proof: the step does not ask when the target does not exist (`choice_does_something`), and the result did not show | equal; changing the result of the pieces arm (always yes or always no) brings the test down |
| `_clear_to_pending_combat` (8) | `aborto-combate`: Min defends with the Poof, an override takes her out of range with the Smoke Bomb request open; redone, the step aborts with the combat on the stack | equal; the mutation (always `false`) brings the test down. Line 163 remains |
| `_resolve_lane_bound` (6) | `necromancia-refeita`: Dodger's Necromancy with two minions in limbo; an override with the minion request open (redoes with the stored tile) and another that leaves a single candidate (forgets the tile) | equal; the mutation of the "forgets the tile" branch brings the test down. 1365-1366 remain (minion out of limbo: Rust refuses the answer before the engine, an intentional difference of section 7 of `docs/pesquisa/servidor-rust.md`) and the guards 1323, 1334-1335, 1345-1346 |
| Server cleanup by age (~60 lines in 9 functions) | `gravar_limpeza.py`: Python's routines (`expire_unjoined_games`, `cleanup_stale_games`, `unload_idle_finished_games`, `cleanup_old_replays`) run in-process over 28 situations (not opened, idle, finished, pinned by a report or link, spectator, orphan log, zero TTL), compared on who stays registered and who keeps the save and the replay | **one divergence, fixed**: a not-opened and idle game kept the log in Rust (the "idle" rule ran before). Three intentional differences (two known by the test in `server/tests/limpeza.rs`, the invalid-TTL one only described in `docs/pesquisa/servidor-rust.md`) |
| Malformed answers to `SELECT_NUMBER`, `SELECT_UNIT`, `SELECT_CARD`, `SELECT_HEX` | `torta-machado-corpo-a-corpo`, `torta-machado-a-distancia`, `torta-movimento`, `torta-numero-decimal`, `-decimal-inteiro`, `-texto-com-espacos`: the staged table takes Brogan to the request (the session probe never got there) and the `selecoes_tortas.py` battery runs one answer at a time | **one divergence, fixed**: Python's `int()` accepts `true`, `1.5`, `2.0` and `" 1 "` in `SELECT_NUMBER` and Rust refused them (it now reads the same). In the other three types Rust's refusal remains an intentional difference |
| The effects' `affects` (`stats` and `validation_effects`, 10 lines) | `efeitos-filtros`: the nine `affects` values in value bonuses (allied and enemy source) and in global `target_prevention`, with both heroes side by side and an attack card in hand; it now checks the request left open after each move (`next`: type, text and ids) | equal; inverting `all_minions` brings the test down. 102 and 141 (stats) and 145 and 182 (effects) remain: guards |

**New intentional differences** (each with the reason in the test's code): Rust never deletes the log of a game that exists only by the replay TTL; `GOA2_GAME_TTL_DAYS=0` turns the deadline off in Rust; an invalid TTL in the environment is a server game error (Python falls back to the default; the message names the variable and the value, for example `GOA2_GAME_TTL_DAYS="cinco" is not a valid number`). **Decided by Jonathan on 09/12: both stay as in Rust** (`0` turns it off, and the invalid value does not let the server start). And, in the unit, card and tile requests, the malformed answer that Python understands is refused by Rust.

**Not reached in this batch** (remains as class 1, with the note in `julgamentos.py`): `validate_movement_path`, `_entity_team`, `CountCardsStep`, `RazzleMirroredPushStep`, `get_computed_stat`'s `minimum_result` floor, `PlaceTurretStep`, `RespawnHeroStep`, `ForceDefenseCardMovementStep` and the 117 functions of 1 or 2 lines. None fails by a known rule: each one asks for a new staged game.

**Performance benchmark:** nothing on the hot path was touched (the cleanup runs every 5 min on the server; `selection_from_json` is only called on a player's answer), so there is no before-and-after number to record.

## Batch D (version 6)

Fixes batch D (`consertos-d`): the server (disk) and the engine, each item with a staged game in Python checked decision by decision in Rust, or the reading that proves the rule cannot be reached in version 12. Numbers from `tools/varredura/delta_cobertura.py --de 5 --para 6` (over the 11 new games and probes, under `coverage`): class 1 from **445 lines in 185 functions to 373 in 172**.

| Item | What was built | Result |
|---|---|---|
| Unloading of the finished game, restart with it and `restore_all`/`_load_unloaded`/`restore_from_save` | `tools/servidor/disco.py --roteiro acabada`: a game of 1,183 decisions to the end on both servers (the same seed), the refusals after the end, the unloading from memory (in Python, `POST /_test/unload` calls `unload_idle_finished_games(idle_seconds=0)`; in Rust, `GOA2_MAX_GAMES=1` and a new game), two restarts (SIGKILL and SIGTERM) and the game's link | 40 requests, 0 differences outside the list. `_load_unloaded` 12 to 3, `restore_from_save` 10 to 3, `get`, `restore_all`, `save_game`, `load_game` and `load_game_payload` closed |
| Damaged save | `--roteiro corrompida`: seven forms (empty, garbage, cut, empty object, list, missing key, folder in place of the file), each in a game, plus a healthy control game, and the restart | 39 requests, 0 differences |
| Folder with no permission | `--roteiro permissao`: read-only folders and files, and the data and logs folders with no permission at all | 27 requests. **Divergence found and fixed:** with a disk without writing Python creates the game (`save_game` swallows the error and the creation answers 201) and Rust answered 500. Now the game is born in memory and the log catches up when the disk returns (`server/tests/persist.rs`, two tests that fail without the fix). Intentional difference (09/12): with only the games and replays folders without permission Python starts empty and Rust does not start (`Config::check_dirs`); with the logs one too, both do not start |
| Full disk | `--roteiro cheio`: a 1 MiB `tmpfs` (`unshare -Urm`, without root) really filled, the game continuing, a creation, the disk freed without restarting and the restart | 15 requests, 0 differences (after the fix above; before, the creation gave 500 and Rust's log stopped forever). The cut line that the full disk leaves is trimmed and the half-written `meta.json.tmp` is deleted |
| `RazzleMirroredPushStep` | `situacoes-razzle` (`gravar_situacoes.py`): Magic Trick with the enemy beside and a mine behind him, the 1-tile push (ends on the mine, which he drops) and the 2-tile one (crosses the mine), the malformed answer to `SELECT_UNIT` (the piece itself), to `SELECT_NUMBER` (9) and a text that is not a number | equal; three Rust mutations (accept the target the request did not offer, not drop the mine at the end, treat the mine as a wall) bring down `tests/trace.rs`. `resolve` and `_preview_push` leave class 1 (the map's end, line 413, cannot be reached: the outline of the six maps is terrain) |
| `apply_stat_value_only_if_result_at_least` floor of `get_computed_stat` | `efeitos-piso`: six value effects (movement and initiative) with the floor accepted and refused, and the round played on top (the movement range and the turn order weigh the value) | equal; the mutation (the floor never refuses) brings the test down. Line 262 remains (basic action bonus: only Cordelia, beta) |
| `torta-*` battery | sanity asked for by the batch: Rust's `Session::answer` starts accepting the malformed answer and moving on with the first option | the four `crooked_*` and `numbers_*` tests fail (the next request differs in all of them), so the battery catches a Rust that starts accepting |
| `Hex._round`, `validate_movement_path`, `_entity_team`, `CountCardsStep.resolve` | read: `_round` is never called; `validate_movement_path` only runs without `state` in the lines that remained (the three callers pass `state`); `_entity_team` asks for a token as the actor; `CountCardsStep` only counts the discard in the game's six builds | class 3 (dead or unreachable in version 12), with the reason in `julgamentos.py`. Line 114 of `validate_movement_path` (`max_steps <= 0`) is read, not proven by a game |
| `PlaceTurretStep`, `RespawnHeroStep`, `ForceDefenseCardMovementStep` | the last two were already in class 3 with no class 1 line (checked in `situacoes-respawn` and `situacoes-acao`); the first has both builds (Trinkets) with `owner_id` and a free tile from a mandatory `SelectStep` | 796 remains (step skipped by `active_if_key`, reachable): it needs a Trinkets table that chooses option 2 or 3 of Salvage or Redeploy |

**New intentional difference** (swapped by Jonathan's decision on 09/12): with the data **and** logs folders without permission both do not start (Python by `PermissionError` in the cleanup of orphan logs, Rust by `Config::check_dirs`, which says which folder cannot be read). With only the games and replays folders without permission Python starts empty and the games vanish (401); Rust does not start, so it does not look like the games vanished (entry in `comparar_rest.py`, text in `docs/pesquisa/servidor-rust.md`, section 7).

**Performance benchmark:** the change is in `GameLog::append` (the queue of lines waiting for the disk), on the path of each move with the log on. `envio --mesa 5x5 --semente 3 --decisoes 300` (no disk, alternating before and after on cpu 5, three passes): `hash=2515d28040d8ec62` on both, the same allocations (4,370 per command) and the time within the noise (average command 0.81 to 1.04 ms before, 0.81 to 0.94 ms after). The path with the log does not go through `envio`: the cost per record continues to be one `open` and one `write`, with one more `push` and `pop` of a `VecDeque`; it was not measured separately.

**Class 1 remainder (373 lines in 172 functions):** the largest are `server/ws.py::game_ws` 11, `routes_games.pass_turn` 9 (the `pass` by REST with a hero who can pass), `replay._apply_decision` 7, `app._cleanup_loop` 6, `routes_replays._get_cursor` 6, `ws._expire_override` 6, `session._determine_winner` 5, `movement.MinePathChoiceStep._get_moving_unit_id` 5, `utility.ComputeDistanceStep.resolve` 5, `utility.ApplyAfterAttackCardTextStep.resolve` 5, `admin.require_admin` 5, `_load_unloaded` 3 (the save of a finished game that gets damaged after being indexed) and `restore_from_save` 3 (the replays folder without writing on restart), plus the 117 functions of 1 or 2 lines.

## Batch E (version 7)

Fixes batch E (`consertos-e`): the last server items of class 1, the two engine panics, and the first of the small functions. Numbers from `tools/varredura/delta_cobertura.py --de 6 --para 7` (over the probes below, under `coverage`): class 1 from **373 lines in 172 functions to 239 in 132**.

| Item | What was built | Result |
|---|---|---|
| `require_admin`, the unknown bug report, link and replay behind the gate | `tools/servidor/sonda_admin.py <python\|rust> <port> <folder> <output.jsonl> [--semente <Python's>]`: the server with `GOA2_ADMIN_TOKEN`, the nine ways of presenting the token on the three routers, the unknown things behind it | 114 requests, 0 differences outside the list. `require_admin` 5 to 0 |
| Replay cursor and the caches (`_get_cursor`, `_game_lock`, `index_for_round_turn`, `get_replay_meta`, `get_replay_state`) and forged logs | the same probe: a game played by REST seen while it grows (the cursor is kept), going back, past the end, the 40 other logs that push the cache of 8 cursors and the one of 32 locks; eight logs the server did not write (no header, a hero that does not exist, a card that is not in the hand, a decision nobody knows...) | equal on the content. **Intentional difference** (`comparar_rest.py`, `log_estragado`): the text of the error of each forged log is Python's `ValueError`, and a log with no header answers 400 on Python's metadata route and 422 on Rust's (Rust names the record) |
| `_cleanup_loop`, `_unjoined_sweep_loop` | `gravar_limpeza.py --loop` runs the real two loops of `app.py` (one pass each, the `sleep` replaced) over the same table of games and replays | the recording is identical to the direct one (`tests/fixtures/limpeza.json` did not change), so the loops do nothing but call the routines, in this order. `_cleanup_loop` 6 to 0 |
| `_load_unloaded`, `restore_from_save`, the WebSocket 4004 | `disco.py --roteiro acabada --arruina-descarregada` (a finished game unloaded and its save ruined) and `--roteiro cheio --reiniciar-cheio` (restart with the disk still full) | **Intentional differences** (`comparar_rest.py`): a ruined save after the unload makes Python forget the game (WS 403, then 401 `Invalid token`) and Rust mark it `Broken` (WS `ERROR` and close 1011, REST 500 with the reason; it stays so until the restart, so the table notices); the restart with a full disk keeps in Rust what the log has (never behind Python). `restore_from_save` 3 to 0 |
| `game_ws`, `pass_turn`, `_expire_override`, `_decision_label`, `get_override_history`, the commit | `tools/servidor/sonda_mesa.py`: Arien, Brogan and a spectator on the WebSocket (the server with `GOA2_OVERRIDE_TIMEOUT_SECONDS=2` and the replay routes open): a move of the starting space, a second commit (refused, WS and REST), a card that is not in the hand, `PING` at a card on the table / the other's / not on the table, two in a row, `POINTER` hidden, at a zone, from the spectator, `pause` with no clock, a proposal nobody votes on that expires and the vote afterwards, Brogan's hand taken to the discard by five overrides and `POST /pass` for him (the only way to a hero who can pass by REST), the history seen by the three, the rollback by the actor and by the others, and a proposal of the only player still connected (applied at once) | 57 requests, 0 differences outside the list. `pass_turn` 9 to 0, `_expire_override` 6 to 0, `_handle_override_message` 1 to 0, `game_ws` 11 to 6 |
| `uncommit_card`, `_normalize_ping_target`, the two-card paths of the commit | `sonda_mesa.py --cena emmitt` (its own server: the seed is of the first game): Emmitt at level 8 (an override), the first and the second commit, `PING` at the extra card before and while the second is pending, a third commit (refused), the take-back of the second and then of the first (LIFO), one more take-back (refused), the commits again and `FINISH_PLANNING` twice, Brogan's commit that reveals the turn, and the replay walked (10 positions) | 30 requests, 0 differences outside the list. `uncommit_card` 4 to 0, `_normalize_ping_target` 2 to 0 |
| Step parameters that no builder fills: `CastSpellStep._caster_id`, `RemovePreparedSpellsStep._caster_id`, `RestoreSpentLifeCounterStep`, `SwapWithDeckCardStep._resolve_hero`, `SpawnHeroPieceStep._origin_hex`, `CheckAdjacencyStep`, `ForceDiscardOrDefeatStep`, `TriggerMineStep`, `CheckUnitTypeStep`, `CombineBooleanContextStep` | read: every construction of each class in `src/goa2/` (engine and heroes' `scripts/`) was listed; the lines that remained are the branches of a parameter that all of them leave empty (`caster_key`, `hero_key`, `origin_key`, `unit_a_key`, `killer_key`, the context keys of the mine, `expected_type` other than `HERO`, `operation` other than `AND`) | class 3 (unreachable in version 12), the reason of each in `julgamentos.py` (it names the builders). Read, not proved by a game: if a hero ever builds one of them with the parameter, the verdict has to be undone |
| `replay._apply_decision` | the same probe walks `/replays/{id}/state?decision=k` for all 10 positions of that game (`starting_position`, `commit`, `ov_patch`, `pass`) and compares a hash of the omniscient view | equal in the 10 positions. `_apply_decision` 7 to 0 (`ov_rewind` has its own driver) |
| History of a game whose log could not be written | `disco.py --roteiro permissao` gained the `GET /overrides/history` of the game born on a read-only disk | both answer `{"total": 0, "decisions": []}` |
| `CreationLimiter` (`_expire`, `retry_after`, `_maybe_sweep`) | `tools/servidor/gravar_limite_janela.py`: Python's real limiter on a fake clock (it takes `clock` as an argument), 8,109 creations in bursts, minutes and jumps past the window, a flood of 2,500 IPs inside one window and a staged stretch that only the sweep's doubling threshold tells apart; for each one, the answer of `retry_after` and how many IPs are counted afterwards (`tests/fixtures/limite-janela.json`, `server/tests/limite.rs` redoes it in `Limiter::begin_at`/`spend`) | equal at every step (134 refusals, the count drops 467 times, peak 2,503 IPs); the mutation that keeps the threshold at the count instead of doubling it brings `limite.rs` down at event 7,200. The three functions leave class 1 |
| `_determine_winner`, `MinePathChoiceStep._get_moving_unit_id`, `ComputeDistanceStep.resolve`, `ApplyAfterAttackCardTextStep.resolve`, `PlaceTurretStep.resolve` | read | class 3 (unreachable in version 12) with the reason in `julgamentos.py`: `GAME_OVER` is only set by `TriggerGameOverStep`, which records the winner; the only builder of each of the other four always passes the key that makes the other branches useless (`MoveUnitStep` passes `unit_id`, Silverarrow's Lead Astray passes `unit_key` and `hex_key` from a `RecordHexStep`, Min's red card has no attack with a custom target key, both Trinkets builds carry `owner_id` after a mandatory free-tile `SelectStep`). 796 of `PlaceTurretStep` is the `should_skip` that `process_stack` already did before `resolve` (the same holds for the guard at the head of every `resolve`: the handler skips first; the only direct `.resolve` callers are `overrides.py:538` and `engine/probe.py`) |
| Dead code and race-only lines of the server | read | class 3: `ws.broadcast` and `DraftRegistry.remove` have no caller outside Python's tests; `draft_ws` 103-105 cannot run (the token's draft is in the registry and `get` follows with no `await`); `get_override_history` 114-115 (`PlayerDep` answers 403 first, recorded); `_position_name` (format 1 shares); `phases.commit_card` 62 and 86 and `ws._handle_commit_card` 454 (guards behind the card-in-hand check and the token). `game_ws` 1116, 1154, 1260, 1266 are the clock races (the decision that lost the deadline, the automatic events riding the answer): **redone by the clock rig** (`gravar_relogio.py` with a fake clock, 234 steps of `Decision already timed out`, checked by `server/tests/clock.rs`), not executed by `game_ws` itself; 1201-1202 is a guard (the sender's socket is in the room) |

**Panics removed (part 2).** `src/engine/mod.rs` had two panics that a game can reach: `assert!(count <= 1000, ...)` (a stack that never empties) and `expect("asked with no request")` (a step that asked and left no request). Both are now `EngineError { StackLoop, AskedWithoutRequest }` (`src/error.rs`), returned by `try_process_stack`, `try_process_stack_anchored` and `try_process_stack_until` (the cap is `MAX_STEPS_PER_RUN`). The session propagates it as `CommandError::Engine` (`rollback`, `advance_none`, `answer`, `after_planning`); `apply_override_decision` and `set_life_counters` turn it into an `OverrideError` with the code `invalid_result`; the live game (`Outcome::Failed`, which replaces `Outcome::Panicked`) restores the snapshot of state, session and clock, logs it, and answers the author `Internal error while processing the command; the game state was not changed` (REST 500), exactly as for a panic caught, so the other players hear nothing. The functions that panicked (`process_stack*`) stay for the bot, the tests and the ruler, which call them with a stack they built. Tests: `tests/engine_faults.rs` (a stack past the cap is an engine error; the session returns it instead of panicking), the unit test `a_step_that_asked_without_a_request_is_an_engine_error` and `server/tests/panic.rs::engine_error_restores_the_game_and_only_the_author_hears_it` (a stack of 1,001 junk frames under the waiting step: one `ERROR` to the author, the state and the request id unchanged, and the same answer works once the junk is drained). The `asked with no request` branch is only tested at the helper (`asked_player`): no step can return `asked` without `State::ask` filling the request, so the situation cannot be built through a game. **Ruler** (`examples/regua.rs`, 8 s per pass, before and after alternating on cpu 5, 8 rounds): usual 820,218 to 811,636 decisions/s (-1.0%), `--mesa` 480,712 to 468,845 (-2.5%): inside the noise, the same binary varies 3 to 6% from one round to the next; a round contaminated by load was left out. The check is a `Result` the hot loop already paid for with the `assert!`.

**`not_ported!` (part 2).** The 30 points of `src/` were read again against today's server and bots: none is reachable through WebSocket, REST, override or log replay (the table in "Generated tables" keeps each verdict). `tests/effect_arms.rs` covers the 7 of "effect without an arm"; the others are invariants.

**Class 1 remainder (239 lines in 132 functions).** In the server, `game_ws` is gone to class 3 above; what is left is `time_control` (`_apply_planning_timeout` 4: the planning deadline of a hero with an empty hand passes his turn; `timed_rest_mutation` 3, `apply_due_timeouts`, `reconcile_game_clock`, `resume_timers`, `merge_timer_events` 1 each: the REST move that arrives after a deadline that has not been processed), `registry` (`remove` 3, the cancel of the bot, timer and override-expiry tasks of a removed game; `_managed_from_save` 4, the bot specs in the save; `unload_idle_finished_games` 4), `share_mint` and `shares.share_for_game` (a failing `bake` and a failing index write), `rollback_action` 545-546 (a rollback with no snapshot: it needs a frozen rollback or a restart in Python), `routes_overrides._decision_label` 82 and 93-94, and the rest of the 117 functions of 1 or 2 lines of the engine, which ask for staged games.

## Final pass (version 4)

**Effect without an arm.** `tests/effect_arms.rs` calls, for each card of the 32 ready heroes and each hook that Python implements (`build_steps`, `build_defense_steps`, `build_on_block_steps`, `should_offer_passive`, `on_ultimate_unlocked`, `get_passive_steps`, `get_action_prevention_reason`, list in `tests/fixtures/ganchos.json`, exported from Python by `tools/conferencia/export_ganchos.py`), Rust's hook and fails if it lands in the `not_ported!` of `src/effects/mod.rs`. It found **5 arms that were missing**, all of cards that Python leaves without a `build_steps` (the `CardEffect` default is the empty list, and no turn path plays the card as the primary action): Arien's three defenses (`aspiring_duelist`, `expert_duelist`, `master_duelist`) and the passive ultimate (`living_tsunami`), and Wuk's passive ultimate (`march_of_nature`); they came in as an empty arm. No ready hero effect reaches the 7 "effect {id}" `not_ported!`s any more.

**The other `not_ported!`s.** The 23 that remain have one row each in the generated table (verdict in `NAO_PORTADO`). One was reachable by outside input: the `clear` (Fast Travel and Clear) with no one acting on the board, which an override (`force_actor` plus `remove_entity` in the middle of the step) builds. It now writes the empty list like Python (with no origin, the `RangeFilter` finds no token) and the step ends; `tests/overrides.rs::clear_without_an_acting_unit_on_the_board_selects_nothing_instead_of_panicking` covers it, and `tests/random_games.rs` gained the overrides fuzz (`OVERRIDE_GAMES`: drawn games with drawn overrides, including `force_actor` and `remove_entity`); it was what found the `clear`, and in 8,000 games it did not reach the others.

**Malformed input on the live Rust (WebSocket and REST), against Python.** Without bringing down the game or the process in any case, and the server kept answering after each round.

- *WebSocket.* `gravar_sessao.py --sala` already sent 58 malformed connections (broken JSON, empty, garbage at the end, deeply nested and open, without `type`, `type` number, null, list or object, `NaN`, binary frame, not an object, a spectator sending what only a player can) and gained the `--torta` scenario: with a request open, a new connection for each malformed answer (the last ones of the session), followed by a `GET_VIEW` that proves the state did not change. The battery (`tools/servidor/selecoes_tortas.py`) has `null`, booleans, decimals, integers beyond 64 bits, empty text, long, with NUL and Unicode, lists and objects nested up to 120 levels, tiles with the wrong sum, without `s`, as text and huge, ids and cards that do not exist, `request_id` missing, null, number, list, object, empty and of 900 characters, malformed `client_action_id`, missing `selection`, 200 KB of text and, per request type, the right form wrapped the wrong way. Run in the final state against both servers with the same seed: **66 cases in a `CHOOSE_ACTION`** (45 decisions) and **63 in an `UPGRADE_PHASE`** (`--torta-tipo UPGRADE_PHASE`), 0 differences outside the list, and the live Rust answering after each round. The `SELECT_UNIT`, `SELECT_NUMBER`, `SELECT_HEX` and `SELECT_CARD` requests have cases in the battery, but the drawn game (Arien against Brogan) did not reach one of them in 400 more decisions, and the scenario was skipped: those request types were left with no live proof against Python (Rust's refusal comes from the same `selection_from_json` for every type, `Invalid selection`).
- *REST.* `gravar_rest.py` gained, in the middle of the game and at the end, the malformed `request_id` in `input`, the malformed answers to the requests (`torta_final`), nested JSON (open, 100 and 150 levels), the 100 KB body and the 3 MB one: 648 requests, 0 differences outside the list.
- *Intentional differences* (each in the list of `comparar_sessoes.py` and `comparar_rest.py` and in section 7 of `docs/pesquisa/servidor-rust.md`): the malformed answer to an open request. Python accepts any selection and asks again with a new `request_id` (200, `INPUT_NEEDED`, `STATE_UPDATE` to all); Rust refuses (`ERROR` `Invalid selection` on WebSocket, 400 on REST) and leaves the state as it was. The exception is the `UPGRADE_PHASE`: Rust asks again like Python (`ResolveUpgradesStep`). A message over 64 KiB closes the WebSocket with 1009 (Python accepts it); a REST body over 2 MiB gives 413; JSON over 128 levels gives 422 `json_invalid` ("recursion limit exceeded", `serde_json`'s limit).
- *Python defect found* (defect 8 in `docs/defeitos-do-python.md`): in an `UPGRADE_PHASE`, an answer with a `card_id` as a list (instead of text) raises an exception inside the step, and since `process_stack` already took the step off the stack, the game is stuck forever. It is the only malformed answer that Python does not forgive; Rust treats it like the rest (asks again, no state lost). The `torta-dif-upgrade-carta-lista` connection is the last of the session for that reason.
- *What the probes that already existed cover of malformed input* (none was duplicated): `gravar_sessao.py --sala` (58 connections, above), `gravar_rest.py` (the 17 malformed bodies per route and the authorization battery), `gravar_draft.py` (the draft messages), `gravar_bots.py` (the table of 132 creations with a malformed value), `sonda_limite.py` (the per-IP creation limit, with the malformed body in front of it) and `server/tests/room.rs` (the room's caps: spectators, messages per second, size), `gravar_overrides.py` (`valores-e-tabuleiro`: malformed value and tile off the map in each operation) with `server/tests/overrides.rs`, and `server/tests/panic.rs` (the game that panics is isolated).

## Method

Reference: `/var/www/html/goa2/goa2-backend.wt/ludoroo-ai` (`src/goa2/`, the same commit as the parity check). Nothing in Python was changed and nothing was installed in its `.venv` (`coverage.py` 7.13.5 was already there). The tools are in `tools/varredura/`, each with its usage at the top.

**Part 1, inventory** (`inventario.py`, `rust_index.py`, `julgamentos.py`). Reads `src/goa2/` through `ast` and, for what only exists at run time (the `Enum`s, the effect registry, FastAPI's OpenAPI), through the reference's own Python. It searches for each name in Rust without comments or out-of-place text literals (`rust_index.py` separates code from comment and from text). Six subjects:

- **tipos**: each value of each rule `Enum` against the `enum` variant (name without `_`, without the `Step`/`Filter` suffix) or the text between quotes in Rust. `StepType` and `FilterType` are tied to the classes by each one's default `type`.
- **efeitos**: the 618 registered `effect_id`s against the `"id" =>` arms of each hero's `HeroEffects`, hook by hook (the id has to be in the body of the hook function; when it only appears in the file it is "hook outside the body": table of ids, `if id != ...`).
- **api**: the OpenAPI routes and FastAPI's WebSocket ones against axum's `.route(...)`; the `type`s of the messages of `ws.py` and `draft_ws.py`; the fields of each request model (`server/models.py`).
- **simbolos**: every module, class and function of `src/goa2/` against Rust (name in code or comment, owner module, or a verdict written by hand in `julgamentos.py`). Classes: (a) ported, (b) still to port, (c) left out on purpose (beta, tool, AI owned in `bot-no-rust.md`, legacy path, Python's save format), (d) dead code in Python. What the name does not find but some recording **executed** (`--cobertura`) counts as ported under another name: the checked games redo the decision in Rust.
- **naoportado**: Rust's `not_ported!`s.
- **versoes**: the 12 gates of `rules_version.py` and where each one is read.

**Part 2, coverage** (`cobertura_partidas.py`, `cobertura_servidor.py`, `relatorio_cobertura.py`). `coverage.py` in parallel mode (`core = sysmon`, with no measurable cost on Python 3.14: the games' outputs came out identical to before), one data file per process, joined with `coverage combine --keep` in a temporary folder. Three sources:

- **fixtures**: the runs of `FIXTURES` in `tools/conferencia/regravar_fixtures.py` (with the views on, as in the original) plus `gravar_empurrao.py`, with the output in a temporary; version 4 also runs the fixtures without a recipe (`situacoes-*`, `efeitos-completos`, reading each one's header) and the themes of `gravar_situacoes.py`, 212 runs in all (119 in version 1);
- **hunt**: `--seed-base 900`, 200 games per map on the 6 maps (100 runs of 2 seeds per map), with 1 to 3 heroes per side on the one-lane maps and up to 5 on the two-lane ones, `QUICK` and `LONG`, and the 4 players of `trace_games.py`'s `--agent`, without the views;
- **server**: the Python server comes up under `coverage` and receives the probes of `tools/servidor/`: `gravar_sessao.py` (game, undo, rewind, clock, pre-game, room and overrides), `gravar_draft.py`, `gravar_bots.py` (the 3 scenarios), `comparar_replays.py` and `jogar_ate_o_fim.py` against the same server (only to exercise replay, link and report), `sonda_limite.py`; and `gravar_prejogo.py`, `gravar_relogio.py` and `gravar_overrides.py`, which build the game by hand and run directly under `coverage run`. Version 4 added the groups `rest` (`gravar_rest.py`, with and without `--relogio` and the whole game in `QUICK`), `reinicio` (`reiniciar.py` and `reiniciar.py --relogio`), `cors` (`sonda_cors.py`), `fecho` (the game wrap-up probe) and the sessions `--passa`, `--sala`, `--sala --razzle` and `--torta` (including `--torta-tipo UPGRADE_PHASE`).

Each function of `engine/`, `domain/`, the heroes' `scripts/`, `server/` and `draft/` receives the count of unexecuted executable lines and a class: **1** reachable rule that was never exercised; **2** beta (Cordelia); **3** guard or dead code (only `raise`, empty return, log; or no reference in `src/`); **4** tool-only or AI-only (referenced only by `automata/`). The class comes, in this order, from `julgamentos.NAO_COBERTO` (a hand-written verdict, with the reason and how to reach it), from the module and from automatic rules; what is left shows up as `1?` and is reviewed before going into the report (in version 4 the `1?` class stayed at 0: each class 1 function has a written verdict, and the table shows each one's note).

**Part 3, pending items**: read in the code of Rust and of the `master` frontend, and the first one checked by running the engine (a test program outside the repo, which builds a `SelectNumber` request and passes it the text and the number).

## What the sweep did not look at

- **Python's restart** (registry, JSON save, cleanup by age): version 4 measured the restart with a game in progress (`reiniciar.py` under `coverage`); 91 lines in `server/` and 11 in `engine/persistence.py` remain, which are the unloading of a finished game from memory, the cleanup by age (`cleanup_stale_games`, `cleanup_old_replays`), orphan logs, the reuse of a game loaded from the save and disk errors: no probe waits for days or closes the game with the server up. Rust has the rule (`Registry::sweep_at` and the tests of `server/tests/persist.rs`), and it was not compared with Python.
- **Logs of old rules versions** (1 to 11): the 12 gates stay in the code, but every recording is of version 12. The coverage of a legacy path proves nothing about Rust, which only plays 12.
- **Line coverage, not branch or value coverage**: an executed line may have taken only one of the paths, and the parity check compares decision by decision, not every possible value. Measuring branches (`branch = True`) costs more and was not done.
- **Code that runs outside the measured process.** The server bakes links and checks the log in child processes; for those I measured with `concurrency = multiprocessing`, but only in the replay probes (the other probes, which also trigger the check at the end of the game, ran before and without it). What the AI runs in search processes (`bounded_compute.py`, `workers.py`) was not measured and is in class 4.
- **The AI** (`automata/`, search bots): left out on purpose, owned in `docs/pesquisa/bot-no-rust.md`. The lines of `server/bots.py` and of the rest of `server/` that only the AI calls, plus `replay_game`, `load_clock_telemetry` and the log self-verification (`verify_replay*`, 30 lines that no route uses), are class 4 (308 lines).
- **Rust**: no `llvm-cov`. `cargo llvm-cov` is not installed on this machine and the work rule is not to download anything, so Rust's line coverage was left out. The tables say what Python does with no pair in Rust, not what Rust executes without having been checked; what replaces them, in part, are the coverage-by-construction proof tests (`tests/effect_arms.rs` for the effect hooks, the overrides fuzz and the games one of `tests/random_games.rs`).
- **The frontend**: I read the `master` code (`OptionPicker.tsx`, `PickerDock.tsx`, `useGameSocket.ts`, `src/api/`) and did not run it against Rust; the refusal of the numeric text was proven by running the engine, not the browser.
- **The names**: the inventory searches for names and literals in Rust. A value that Rust writes another way with neither of the two falls as "without a pair" (a false positive, reviewed by hand in this round); the opposite (a name that exists in Rust but does something else) the inventory does not see, and the games' parity check is what catches it. The 1,652 "ported" symbols are by name, by owner module or by having been executed in the recordings that Rust redoes.
- **Rust's server against Python in the probes**: the coverage probes (those of `cobertura_servidor.py`) ran only against Python. The Rust-against-Python parity check is that of the `tools/servidor/` probes, done in slices F4 to F13 and, in version 4, in the pairs of the malformed input (each probe in Python and in Rust with the same seed, compared by `comparar_sessoes.py` and `comparar_rest.py`).
- **Rogue** (Python's test hero, outside the registry) and **Cordelia** (beta): left out.

## Generated tables

The two parts below are generated by `tools/varredura/inventario.py --atualizar docs/varredura-python.md` and `tools/varredura/relatorio_cobertura.py --atualizar docs/varredura-python.md`. Do not edit them by hand: the verdict of each row is kept in `tools/varredura/julgamentos.py`.

<!-- varredura:inicio -->
### Closed types (Python's `Enum`s)

Each value is searched for in Rust as an `enum` variant (name without `_`, without the suffix `Step` or `Filter`) or as text between quotes (the value or the name). Whatever has neither is a finding, listed below with the classification.

| Enum | Module | Values | With a pair | Rust enum (values) | Without a pair |
|---|---|---|---|---|---|
| `ActionType` | `domain.models.enums` | 8 | 8 | `Action` (8), `Stat` (3) | 0 |
| `AffectsFilter` | `domain.models.effect` | 9 | 9 | `AffectsFilter` (8) | 0 |
| `CardColor` | `domain.models.enums` | 6 | 6 | `Color` (6), `Team` (2) | 0 |
| `CardContainerType` | `domain.models.enums` | 4 | 4 | `Zone` (4), `CardContainer` (4), `CardState` (3) | 0 |
| `CardKnowledgeStatus` | `domain.card_knowledge` | 4 | 0 | text only | 4 |
| `CardState` | `domain.models.enums` | 10 | 10 | `CardState` (10), `Zone` (3), `CardContainer` (3) | 0 |
| `CardTier` | `domain.models.enums` | 5 | 5 | `Tier` (5) | 0 |
| `ClockKind` | `domain.time_control` | 4 | 4 | `ClockKind` (4), `Phase` (3), `Pool` (3) | 0 |
| `ClockStatus` | `domain.time_control` | 5 | 5 | `ClockStatus` (5) | 0 |
| `DisplacementType` | `domain.models.enums` | 4 | 4 | `DisplacementType` (4), `PositionRecord` (2) | 0 |
| `DraftActionType` | `draft.models` | 2 | 2 | `Action` (2) | 0 |
| `DraftStatus` | `draft.models` | 4 | 4 | `Status` (4) | 0 |
| `DurationType` | `domain.models.effect` | 4 | 4 | `DurationType` (4) | 0 |
| `EffectType` | `domain.models.effect` | 29 | 29 | `EffectType` (29) | 0 |
| `FilterType` | `domain.models.enums` | 53 | 53 | `Filter` (49), `Bound` (6), `AuraFilter` (2) | 0 |
| `GameEventType` | `domain.events` | 38 | 38 | `EventType` (38) | 0 |
| `GamePhase` | `domain.models.enums` | 7 | 7 | `Phase` (7), `ClockKind` (3), `Pool` (2) | 0 |
| `GameType` | `domain.models.enums` | 2 | 2 | `GameType` (2) | 0 |
| `HexDirection` | `domain.hex` | 6 | 6 | text only | 0 |
| `InputRequestType` | `domain.input` | 22 | 13 | `ReqKind` (13) | 9 |
| `MarkerType` | `domain.models.marker` | 3 | 3 | `MarkerType` (3) | 0 |
| `MinionType` | `domain.models.enums` | 3 | 3 | `MinionType` (3), `Blocks` (2) | 0 |
| `PassiveTrigger` | `domain.models.enums` | 16 | 16 | `Trigger` (16) | 0 |
| `ResolutionStep` | `domain.models.enums` | 3 | 0 | text only | 3 |
| `RuneType` | `domain.models.enums` | 4 | 4 | `Rune` (4) | 0 |
| `SessionResultType` | `engine.session` | 4 | 4 | `ResultType` (4) | 0 |
| `Shape` | `domain.models.effect` | 6 | 6 | `Shape` (6) | 0 |
| `SpawnType` | `domain.models.spawn` | 2 | 2 | `SpawnKind` (2), `EntityKind` (2), `UnitKind` (2) | 0 |
| `StatType` | `domain.models.enums` | 6 | 6 | `Stat` (6), `Action` (3) | 0 |
| `StepType` | `domain.models.enums` | 139 | 130 | `Step` (129), `Args` (2) | 9 |
| `TargetType` | `domain.models.enums` | 6 | 6 | `TargetType` (5), `V` (4), `Val` (2) | 0 |
| `TeamColor` | `domain.models.enums` | 2 | 2 | `Color` (2), `Team` (2), `Face` (1) | 0 |
| `TokenType` | `domain.models.enums` | 15 | 15 | `TokenType` (15) | 0 |

**`CardKnowledgeStatus` without a pair (4):** `EXACT` (c: the AI's card knowledge (`heuristic_agent`), owned in `bot-no-rust.md`), `INFERRED` (c: the AI's card knowledge (`heuristic_agent`), owned in `bot-no-rust.md`), `UNAVAILABLE` (c: the AI's card knowledge (`heuristic_agent`), owned in `bot-no-rust.md`), `INCONSISTENT` (c: the AI's card knowledge (`heuristic_agent`), owned in `bot-no-rust.md`)

**`InputRequestType` without a pair (9):** `NONE` (d: returned by `GameState.awaiting_input_type` without a request; never goes to the client), `ACTION_CHOICE` (d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it), `MOVEMENT_HEX` (d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it), `DEFENSE_CARD` (d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it), `TIE_BREAKER` (d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it), `SELECT_ALLY` (d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it), `FAST_TRAVEL_DESTINATION` (d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it), `SELECT_ENEMY` (d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it), `UPGRADE_CHOICE` (d: no game step emits it; only the AI (`automata`) and `scripts/playtest.py` cite it)

**`ResolutionStep` without a pair (3):** `NONE` (d: enum that no code reads), `ACTING` (d: enum that no code reads), `WAITING_FOR_INPUT` (d: enum that no code reads)

**`StepType` without a pair (9):** `GENERIC` (d: value with no step class in Python), `CREATE_MODIFIER` (d: value with no step class in Python), `DRAW_CARD` (d: value with no step class in Python), `RESPAWN_MINION` (d: the class exists, nobody builds it (the game uses `RESPAWN_MINION_AT_HEX`)), `ASK_CONFIRMATION` (d: only a Python test (`tests/engine/test_rollback.py`) builds it), `CANCEL_EFFECTS` (d: only the docstring example builds it), `LOSE_COINS` (c: only Cordelia (beta) builds them), `REVEAL_HAND_CARD` (c: only Cordelia (beta) builds them), `RESTORE_CARD_INITIATIVE` (c: legacy path (`rules_version` below `HURRY_UP_INITIATIVE_OVERRIDE`); Rust only plays the 12)

### Card effects (the registered `effect_id`s)

618 ids registered in Python (cards, items, spells and tokens; `CardEffectRegistry`). For each hook that the effect overrides (`build_steps`, `build_defense_steps`, `build_on_block_steps`, `get_passive_steps`, `should_offer_passive`, `get_action_prevention_reason`, `on_ultimate_unlocked`), the id is searched for as text in the body of the hook function in the hero's `HeroEffects`. "Ids with text" are the ids that appear as text in Rust; "Hook outside the body" counts the hooks whose id is in the hero's file but not in the function body (table of ids, `if id != ...`; the game check is what confirms it); "No hook" are the ones that do not appear anywhere.

| Module | Effects | Hooks (Py) | Ids with text | Hook outside the body | No hook | Note |
|---|---|---|---|---|---|---|
| `arien_effects` | 18 | 19 | 18 | 0 | 0 | hero helper: ported in `src/effects/arien.rs` (the ids are in the effects table) |
| `bain_effects` | 18 | 14 | 18 | 0 | 0 | hero helper: ported in `src/effects/bain.rs` (the ids are in the effects table) |
| `brogan_effects` | 18 | 18 | 18 | 0 | 0 | hero helper: ported in `src/effects/brogan.rs` (the ids are in the effects table) |
| `brynn_effects` | 17 | 2 | 17 | 0 | 0 | hero helper: ported in `src/effects/brynn.rs` (the ids are in the effects table) |
| `cordelia_effects` | 18 | 6 | 0 | 0 | 5 | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `cutter_effects` | 18 | 5 | 18 | 0 | 0 | hero helper: ported in `src/effects/cutter.rs` (the ids are in the effects table) |
| `dodger_effects` | 18 | 10 | 18 | 0 | 0 | hero helper: ported in `src/effects/dodger.rs` (the ids are in the effects table) |
| `emmitt_effects` | 18 | 11 | 18 | 0 | 0 | hero helper: ported in `src/effects/emmitt.rs` (the ids are in the effects table) |
| `garrus_effects` | 18 | 7 | 18 | 0 | 0 | hero helper: ported in `src/effects/garrus.rs` (the ids are in the effects table) |
| `gydion_effects` | 40 | 42 | 40 | 16 | 0 | hero helper: ported in `src/effects/gydion.rs` (the ids are in the effects table) |
| `hanu_effects` | 18 | 3 | 18 | 0 | 0 | hero helper: ported in `src/effects/hanu.rs` (the ids are in the effects table) |
| `ignatia_effects` | 17 | 1 | 17 | 0 | 0 | hero helper: ported in `src/effects/ignatia.rs` (the ids are in the effects table) |
| `min_effects` | 18 | 20 | 18 | 0 | 0 | hero helper: ported in `src/effects/min.rs` (the ids are in the effects table) |
| `misa_effects` | 18 | 7 | 18 | 0 | 0 | hero helper: ported in `src/effects/misa.rs` (the ids are in the effects table) |
| `mortimer_effects` | 18 | 18 | 18 | 0 | 0 | hero helper: ported in `src/effects/mortimer.rs` (the ids are in the effects table) |
| `mrak_effects` | 17 | 13 | 17 | 0 | 0 | hero helper: ported in `src/effects/mrak.rs` (the ids are in the effects table) |
| `nebkher_effects` | 18 | 12 | 18 | 0 | 0 | hero helper: ported in `src/effects/nebkher.rs` (the ids are in the effects table) |
| `razzle_effects` | 18 | 18 | 18 | 0 | 0 | hero helper: ported in `src/effects/razzle.rs` (the ids are in the effects table) |
| `rogue_effects` | 3 | 3 | 0 | 0 | 0 | Python test hero (outside the hero registry; only `tests/` creates it) |
| `rowenna_effects` | 18 | 14 | 18 | 0 | 0 | hero helper: ported in `src/effects/rowenna.rs` (the ids are in the effects table) |
| `sabina_effects` | 18 | 20 | 18 | 0 | 0 | hero helper: ported in `src/effects/sabina.rs` (the ids are in the effects table) |
| `silverarrow_effects` | 18 | 11 | 18 | 0 | 0 | hero helper: ported in `src/effects/silverarrow.rs` (the ids are in the effects table) |
| `snorri_effects` | 18 | 5 | 18 | 0 | 0 | hero helper: ported in `src/effects/snorri.rs` (the ids are in the effects table) |
| `swift_effects` | 18 | 9 | 18 | 0 | 0 | hero helper: ported in `src/effects/swift.rs` (the ids are in the effects table) |
| `takahide_effects` | 20 | 5 | 20 | 0 | 0 | hero helper: ported in `src/effects/takahide.rs` (the ids are in the effects table) |
| `tali_effects` | 18 | 11 | 18 | 0 | 0 | hero helper: ported in `src/effects/tali.rs` (the ids are in the effects table) |
| `tigerclaw_effects` | 18 | 24 | 18 | 0 | 0 | hero helper: ported in `src/effects/tigerclaw.rs` (the ids are in the effects table) |
| `trinkets_effects` | 18 | 6 | 18 | 0 | 0 | hero helper: ported in `src/effects/trinkets.rs` (the ids are in the effects table) |
| `ursafar_effects` | 18 | 16 | 18 | 0 | 0 | hero helper: ported in `src/effects/ursafar.rs` (the ids are in the effects table) |
| `wasp_effects` | 18 | 20 | 18 | 0 | 0 | hero helper: ported in `src/effects/wasp.rs` (the ids are in the effects table) |
| `whisper_effects` | 18 | 13 | 18 | 0 | 0 | hero helper: ported in `src/effects/whisper.rs` (the ids are in the effects table) |
| `widget_effects` | 18 | 18 | 18 | 0 | 0 | hero helper: ported in `src/effects/widget.rs` (the ids are in the effects table) |
| `wuk_effects` | 18 | 16 | 18 | 0 | 0 | hero helper: ported in `src/effects/wuk.rs` (the ids are in the effects table) |
| `xargatha_effects` | 18 | 18 | 18 | 0 | 0 | hero helper: ported in `src/effects/xargatha.rs` (the ids are in the effects table) |

Hooks with no text at all in Rust:

| Module | Effect | Type | Hook | Class | Note |
|---|---|---|---|---|---|
| `cordelia_effects` | `bewitch` | card | `build_steps` | c | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `cordelia_effects` | `jinx` | card | `build_steps` | c | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `cordelia_effects` | `jinx` | card | `get_passive_steps` | c | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `cordelia_effects` | `jinx` | card | `should_offer_passive` | c | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `cordelia_effects` | `witching_hour` | card | `get_action_prevention_reason` | c | beta (`is_playtest`): Cordelia only comes in when it is officially released |

### API: REST routes and WebSocket

Python's routes come from `app.openapi()` and from FastAPI's WebSocket routes; Rust's, from axum's `.route(...)` (`server/src/lib.rs`).

| Route (Python) | Summary | Owner in Rust |
|---|---|---|
| `GET /bug-reports` | List Bug Reports | `server/src/rest_bugs.rs (rest_bugs::list)` |
| `PATCH /bug-reports/{report_id}` | Update Bug Report | `server/src/rest_bugs.rs (rest_bugs::update)` |
| `DELETE /bug-reports/{report_id}` | Delete Bug Report | `server/src/rest_bugs.rs (rest_bugs::delete)` |
| `POST /drafts` | Create Draft | `server/src/rest_draft.rs (rest_draft::create)` |
| `GET /drafts/maps` | List Maps | `server/src/rest.rs (rest::draft_maps)` |
| `GET /drafts/modes` | List Modes | `server/src/rest_draft.rs (rest_draft::modes)` |
| `GET /drafts/{draft_id}` | Get Draft | `server/src/rest_draft.rs (rest_draft::get)` |
| `POST /drafts/{draft_id}/action` | Draft Action | `server/src/rest_draft.rs (rest_draft::action)` |
| `POST /drafts/{draft_id}/captain` | Set Captain | `server/src/rest_draft.rs (rest_draft::captain)` |
| `POST /drafts/{draft_id}/claim` | Claim Hero | `server/src/rest_draft.rs (rest_draft::claim)` |
| `POST /drafts/{draft_id}/join` | Join Draft | `server/src/rest_draft.rs (rest_draft::join)` |
| `POST /drafts/{draft_id}/leave-team` | Leave Team | `server/src/rest_draft.rs (rest_draft::leave_team)` |
| `POST /drafts/{draft_id}/randomize-teams` | Randomize Teams | `server/src/rest_draft.rs (rest_draft::randomize_teams)` |
| `PATCH /drafts/{draft_id}/settings` | Update Settings | `server/src/rest_draft.rs (rest_draft::settings)` |
| `POST /drafts/{draft_id}/start` | Start Draft | `server/src/rest_draft.rs (rest_draft::start)` |
| `POST /drafts/{draft_id}/team` | Set Team | `server/src/rest_draft.rs (rest_draft::team)` |
| `POST /games` | Create Game | `server/src/rest.rs (rest::create_game)` |
| `GET /games/{game_id}` | Get Game View | `server/src/rest_game.rs (rest_game::view)` |
| `POST /games/{game_id}/advance` | Advance | `server/src/rest_game.rs (rest_game::advance)` |
| `POST /games/{game_id}/bug-reports` | Submit Bug Report | `server/src/rest_bugs.rs (rest_bugs::submit)` |
| `POST /games/{game_id}/cards` | Commit Card | `server/src/rest_game.rs (rest_game::commit_card)` |
| `POST /games/{game_id}/cheats/gold` | Give Gold Cheat | `server/src/rest_game.rs (rest_game::cheats_gold)` |
| `POST /games/{game_id}/input` | Submit Input | `server/src/rest_game.rs (rest_game::input)` |
| `GET /games/{game_id}/overrides/history` | Get Override History | `server/src/rest.rs (rest::overrides_history)` |
| `POST /games/{game_id}/pass` | Pass Turn | `server/src/rest_game.rs (rest_game::pass)` |
| `POST /games/{game_id}/planning-done` | Planning Done | `server/src/rest_game.rs (rest_game::planning_done)` |
| `POST /games/{game_id}/ready` | Set Ready | `server/src/rest_game.rs (rest_game::ready)` |
| `POST /games/{game_id}/rollback` | Rollback Action | `server/src/rest_game.rs (rest_game::rollback)` |
| `POST /games/{game_id}/share` | Create Player Share | `server/src/rest_replay.rs (rest_replay::create_player_share)` |
| `GET /games/{game_id}/spectator-token` | Get Spectator Token | `server/src/rest.rs (rest::spectator_token)` |
| `POST /games/{game_id}/uncommit` | Uncommit Card | `server/src/rest_game.rs (rest_game::uncommit)` |
| `GET /heroes` | List Heroes | `server/src/rest.rs (rest::heroes)` |
| `GET /heroes/metadata` | List Hero Metadata | `server/src/rest.rs (rest::heroes_metadata)` |
| `GET /overrides/schema` | Get Override Schema | `server/src/rest.rs (rest::overrides_schema)` |
| `GET /replays` | List Replays | `server/src/rest_replay.rs (rest_replay::list_replays)` |
| `GET /replays/{game_id}` | Get Replay Meta | `server/src/rest_replay.rs (rest_replay::replay_meta)` |
| `POST /replays/{game_id}/share` | Create Share | `server/src/rest_replay.rs (rest_replay::create_replay_share)` |
| `GET /replays/{game_id}/state` | Get Replay State | `server/src/rest_replay.rs (rest_replay::replay_state)` |
| `GET /shared/{token}` | Get Shared Meta | `server/src/rest_replay.rs (rest_replay::shared_meta)` |
| `GET /shared/{token}/state` | Get Shared State | `server/src/rest_replay.rs (rest_replay::shared_state)` |
| `GET /shares` | List Shares | `server/src/rest_replay.rs (rest_replay::list_shares)` |
| `DELETE /shares/{token}` | Revoke Share | `server/src/rest_replay.rs (rest_replay::revoke_share)` |
| `WS /games/{game_id}/ws` | WebSocket | `server/src/ws.rs (ws::game_ws)` |
| `WS /drafts/{draft_id}/ws` | WebSocket | `server/src/draft_ws.rs (draft_ws::draft_ws)` |

### API: WebSocket messages

`type`s handled (`msg_type == ...`) and sent (`{"type": ...}`) in `server/ws.py` and `server/draft_ws.py`, searched for as text in Rust.

| Socket | Direction | Type | Rust |
|---|---|---|---|
| game | client -> server | `CANCEL_OVERRIDE` | ok |
| game | client -> server | `CHEATS_GOLD` | ok |
| game | client -> server | `COMMIT_CARD` | ok |
| game | client -> server | `FINISH_PLANNING` | ok |
| game | client -> server | `GET_VIEW` | ok |
| game | client -> server | `PASS_TURN` | ok |
| game | client -> server | `PING` | ok |
| game | client -> server | `POINTER` | ok |
| game | client -> server | `PROPOSE_OVERRIDE` | ok |
| game | client -> server | `ROLLBACK` | ok |
| game | client -> server | `SET_READY` | ok |
| game | client -> server | `STARTING_POSITION` | ok |
| game | client -> server | `SUBMIT_INPUT` | ok |
| game | client -> server | `UNCOMMIT_CARD` | ok |
| game | client -> server | `VOTE_OVERRIDE` | ok |
| game | server -> client | `ACTION_RESULT` | ok |
| game | server -> client | `ERROR` | ok |
| game | server -> client | `OVERRIDE_PROPOSED` | ok |
| game | server -> client | `OVERRIDE_RESOLVED` | ok |
| game | server -> client | `OVERRIDE_UPDATED` | ok |
| game | server -> client | `PING` | ok |
| game | server -> client | `PLAYER_LINK_REVEALED` | ok |
| game | server -> client | `POINTER` | ok |
| game | server -> client | `READY_UPDATED` | ok |
| game | server -> client | `STARTING_POSITION_UPDATED` | ok |
| game | server -> client | `STATE_UPDATE` | ok |
| draft | client -> server | `GET_VIEW` | ok |
| draft | server -> client | `ERROR` | ok |
| draft | server -> client | `STATE_UPDATE` | ok |

### API: body fields

Field of each request model, searched for as text or identifier in Rust (`server/src/`).

| Model | Field | Rust |
|---|---|---|
| `CreateGameRequest` | `map_name` | ok |
| `CreateGameRequest` | `red_heroes` | ok |
| `CreateGameRequest` | `blue_heroes` | ok |
| `CreateGameRequest` | `cheats_enabled` | ok |
| `CreateGameRequest` | `game_type` | ok |
| `CreateGameRequest` | `time_control` | ok |
| `CreateGameRequest` | `player_names` | ok |
| `CreateGameRequest` | `bots` | ok |
| `CreateBotSpec` | `kind` | ok |
| `CreateBotSpec` | `search` | ok |
| `CreateDraftRequest` | `host_name` | ok |
| `CreateDraftRequest` | `map_name` | ok |
| `CreateDraftRequest` | `game_type` | ok |
| `CreateDraftRequest` | `draft_mode` | ok |
| `CreateDraftRequest` | `cheats_enabled` | ok |
| `CreateDraftRequest` | `max_hero_stars` | ok |
| `CreateDraftRequest` | `time_control` | ok |
| `UpdateDraftSettingsRequest` | `map_name` | ok |
| `UpdateDraftSettingsRequest` | `game_type` | ok |
| `UpdateDraftSettingsRequest` | `draft_mode` | ok |
| `UpdateDraftSettingsRequest` | `cheats_enabled` | ok |
| `UpdateDraftSettingsRequest` | `max_hero_stars` | ok |
| `UpdateDraftSettingsRequest` | `time_control` | ok |
| `JoinDraftRequest` | `display_name` | ok |
| `SetTeamRequest` | `team` | ok |
| `SetCaptainRequest` | `player_id` | ok |
| `DraftActionRequest` | `hero` | ok |
| `ClaimHeroRequest` | `hero` | ok |
| `SubmitBugReportRequest` | `title` | ok |
| `SubmitBugReportRequest` | `description` | ok |
| `CommitCardRequest` | `card_id` | ok |
| `SubmitInputRequest` | `request_id` | ok |
| `SubmitInputRequest` | `selection` | ok |
| `GiveGoldRequest` | `hero_id` | ok |
| `GiveGoldRequest` | `amount` | ok |
| `ReadyRequest` | `ready` | ok |

### Modules, classes and functions of `src/goa2/`

Each class, module function and method (apart from the trivial ones: `__x__`, `model_*` and those of up to 2 lines) is searched for in Rust: the exact word, or without `_`/without the suffix `Step`/`Filter`, in code or in a comment (Rust cites Python's name). A method with no unique name counts as ported if the name appears in a file that cites the class. Classes: **a** ported, **b** still to port, **c** left out on purpose, **d** dead code in Python (no reference in `src/`); the **c** and **d** ones carry the reason. "Owner in Rust" are the files that cite the module (in parentheses, how many citations).

| Module | Lines | Symbols | a | b | c | d | Owner in Rust (citations) |
|---|---|---|---|---|---|---|---|
| `__init__.py` | 0 | 0 | 0 | 0 | 0 | 0 | - |
| `bootstrap.py` | 22 | 1 | 0 | 0 | 1 | 0 | - |
| `data/heroes/__init__.py` | 39 | 0 | 0 | 0 | 0 | 0 | - |
| `data/heroes/arien.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/bain.py` | 313 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/brogan.py` | 307 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/brynn.py` | 312 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/cordelia.py` | 317 | 1 | 0 | 0 | 1 | 0 | - |
| `data/heroes/cutter.py` | 308 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/dodger.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/emmitt.py` | 316 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/garrus.py` | 313 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/gydion.py` | 586 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/hanu.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/ignatia.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/knight.py` | 64 | 1 | 0 | 0 | 1 | 0 | - |
| `data/heroes/min.py` | 311 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/misa.py` | 304 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/mortimer.py` | 322 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/mrak.py` | 308 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/nebkher.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/razzle.py` | 310 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/registry.py` | 141 | 7 | 7 | 0 | 0 | 0 | - |
| `data/heroes/rogue.py` | 97 | 1 | 0 | 0 | 1 | 0 | - |
| `data/heroes/rowenna.py` | 315 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/sabina.py` | 318 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/silverarrow.py` | 315 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/snorri.py` | 305 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/swift.py` | 315 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/takahide.py` | 344 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/tali.py` | 313 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/tigerclaw.py` | 302 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/trinkets.py` | 315 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/ursafar.py` | 304 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/wasp.py` | 299 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/whisper.py` | 320 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/widget.py` | 314 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/wuk.py` | 316 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/xargatha.py` | 300 | 1 | 1 | 0 | 0 | 0 | - |
| `domain/__init__.py` | 0 | 0 | 0 | 0 | 0 | 0 | - |
| `domain/board.py` | 152 | 13 | 13 | 0 | 0 | 0 | `src/domain/board.rs` (1) |
| `domain/card_knowledge.py` | 281 | 14 | 0 | 0 | 14 | 0 | - |
| `domain/events.py` | 88 | 3 | 3 | 0 | 0 | 0 | `src/domain/wire.rs` (2) |
| `domain/factory.py` | 58 | 3 | 3 | 0 | 0 | 0 | - |
| `domain/hex.py` | 281 | 17 | 16 | 0 | 0 | 1 | `src/domain/board.rs` (2) |
| `domain/input.py` | 406 | 12 | 11 | 0 | 0 | 1 | `src/engine/mod.rs` (2), `src/domain/wire.rs` (1) |
| `domain/models/__init__.py` | 77 | 0 | 0 | 0 | 0 | 0 | - |
| `domain/models/base.py` | 41 | 4 | 4 | 0 | 0 | 0 | `src/domain/state.rs` (1) |
| `domain/models/card.py` | 315 | 21 | 12 | 0 | 9 | 0 | `src/engine/rules.rs` (1) |
| `domain/models/effect.py` | 320 | 7 | 7 | 0 | 0 | 0 | `src/engine/active.rs` (1) |
| `domain/models/enums.py` | 359 | 18 | 18 | 0 | 0 | 0 | `src/data.rs` (1), `src/engine/active.rs` (1), `src/engine/steps/selection.rs` (1) |
| `domain/models/marker.py` | 105 | 7 | 7 | 0 | 0 | 0 | `src/domain/state.rs` (1) |
| `domain/models/spawn.py` | 38 | 3 | 2 | 0 | 1 | 0 | - |
| `domain/models/spell.py` | 100 | 6 | 2 | 0 | 4 | 0 | - |
| `domain/models/team.py` | 28 | 2 | 2 | 0 | 0 | 0 | - |
| `domain/models/token.py` | 45 | 1 | 1 | 0 | 0 | 0 | - |
| `domain/models/unit.py` | 368 | 19 | 16 | 0 | 0 | 3 | `src/engine/end_phase.rs` (1), `src/domain/state.rs` (1), `src/engine/phases.rs` (1) |
| `domain/rules_version.py` | 23 | 0 | 0 | 0 | 0 | 0 | `src/engine/replay.rs` (1) |
| `domain/state.py` | 819 | 51 | 45 | 0 | 4 | 2 | `src/domain/state.rs` (1) |
| `domain/tile.py` | 37 | 2 | 2 | 0 | 0 | 0 | - |
| `domain/time_control.py` | 451 | 23 | 23 | 0 | 0 | 0 | `src/engine/clock.rs` (1) |
| `domain/types.py` | 8 | 0 | 0 | 0 | 0 | 0 | - |
| `domain/views.py` | 694 | 16 | 16 | 0 | 0 | 0 | `src/domain/view.rs` (1) |
| `draft/__init__.py` | 0 | 0 | 0 | 0 | 0 | 0 | - |
| `draft/errors.py` | 45 | 11 | 11 | 0 | 0 | 0 | - |
| `draft/models.py` | 63 | 6 | 6 | 0 | 0 | 0 | - |
| `draft/modes.py` | 179 | 13 | 13 | 0 | 0 | 0 | `server/src/draft.rs` (1) |
| `draft/service.py` | 264 | 18 | 18 | 0 | 0 | 0 | `server/src/draft.rs` (1) |
| `engine/__init__.py` | 0 | 0 | 0 | 0 | 0 | 0 | - |
| `engine/effect_manager.py` | 430 | 18 | 14 | 0 | 1 | 3 | `src/engine/active.rs` (1) |
| `engine/effects.py` | 526 | 29 | 25 | 0 | 4 | 0 | `src/effects/mod.rs` (2) |
| `engine/filters.py` | 182 | 0 | 0 | 0 | 0 | 0 | - |
| `engine/filters_base.py` | 101 | 9 | 3 | 0 | 6 | 0 | `src/engine/filters/mod.rs` (1) |
| `engine/filters_cards.py` | 153 | 10 | 10 | 0 | 0 | 0 | `src/engine/filters/turn.rs` (1), `src/engine/filters/cards.rs` (1), `src/engine/filters/mod.rs` (1) |
| `engine/filters_composite.py` | 163 | 5 | 5 | 0 | 0 | 0 | `src/engine/filters/mod.rs` (1), `src/engine/filters/composite.rs` (1) |
| `engine/filters_geometry.py` | 843 | 30 | 30 | 0 | 0 | 0 | `src/engine/filters/geometry.rs` (1), `src/engine/filters/mod.rs` (1) |
| `engine/filters_hex.py` | 869 | 43 | 43 | 0 | 0 | 0 | `src/engine/filters/hex.rs` (1), `src/engine/filters/mod.rs` (1) |
| `engine/filters_units.py` | 584 | 36 | 35 | 0 | 1 | 0 | `src/engine/filters/nebkher.rs` (1), `src/engine/filters/gydion.rs` (1), `src/engine/filters/units.rs` (1) |
| `engine/handler.py` | 248 | 9 | 9 | 0 | 0 | 0 | `src/engine/mod.rs` (1) |
| `engine/hero_pieces.py` | 45 | 3 | 3 | 0 | 0 | 0 | - |
| `engine/map_loader.py` | 276 | 2 | 2 | 0 | 0 | 0 | `src/domain/board.rs` (1) |
| `engine/map_logic.py` | 207 | 6 | 5 | 0 | 0 | 1 | `src/engine/end_phase.rs` (1) |
| `engine/overrides.py` | 820 | 48 | 48 | 0 | 0 | 0 | `src/engine/overrides.rs` (1) |
| `engine/persistence.py` | 181 | 6 | 0 | 0 | 5 | 1 | - |
| `engine/phases.py` | 533 | 15 | 15 | 0 | 0 | 0 | `src/engine/phases.rs` (1) |
| `engine/probe.py` | 114 | 4 | 4 | 0 | 0 | 0 | `src/engine/probe.rs` (1) |
| `engine/rules.py` | 657 | 18 | 17 | 0 | 0 | 1 | `src/engine/rules.rs` (2), `src/engine/active.rs` (1), `src/engine/combat.rs` (1) |
| `engine/session.py` | 437 | 19 | 18 | 0 | 1 | 0 | `src/engine/context.rs` (1), `src/engine/mod.rs` (1), `src/engine/session.rs` (1) |
| `engine/setup.py` | 365 | 7 | 7 | 0 | 0 | 0 | `src/domain/state.rs` (1), `src/engine/snapshot.rs` (1) |
| `engine/starting_positions.py` | 193 | 12 | 12 | 0 | 0 | 0 | `src/engine/starting_positions.rs` (1) |
| `engine/stats.py` | 492 | 11 | 10 | 0 | 0 | 1 | `src/engine/active.rs` (2), `src/effects/mod.rs` (1), `src/engine/combat.rs` (1) |
| `engine/step_types.py` | 221 | 7 | 0 | 0 | 7 | 0 | - |
| `engine/steps/__init__.py` | 164 | 0 | 0 | 0 | 0 | 0 | - |
| `engine/steps/base.py` | 136 | 6 | 6 | 0 | 0 | 0 | `src/engine/mod.rs` (1) |
| `engine/steps/cards.py` | 2681 | 72 | 66 | 0 | 6 | 0 | `src/engine/steps/cards.rs` (2), `src/engine/steps/mod.rs` (1), `src/engine/rules.rs` (1) |
| `engine/steps/combat.py` | 2318 | 56 | 54 | 0 | 0 | 2 | `src/engine/combat.rs` (2), `src/engine/steps/spells.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/effects.py` | 863 | 22 | 17 | 0 | 0 | 5 | `src/engine/active.rs` (2), `src/engine/steps/passives.rs` (2), `src/engine/steps/mod.rs` (1) |
| `engine/steps/markers.py` | 1136 | 30 | 30 | 0 | 0 | 0 | `src/engine/steps/markers.rs` (2), `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/movement.py` | 1982 | 39 | 39 | 0 | 0 | 0 | `src/engine/steps/movement.rs` (2), `src/engine/steps/mod.rs` (1), `src/engine/context.rs` (1) |
| `engine/steps/phases.py` | 422 | 19 | 19 | 0 | 0 | 0 | `src/engine/context.rs` (1), `src/engine/steps/phases.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/pieces.py` | 555 | 19 | 19 | 0 | 0 | 0 | `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1), `src/engine/steps/pieces.rs` (1) |
| `engine/steps/reactions.py` | 440 | 8 | 8 | 0 | 0 | 0 | `src/engine/combat.rs` (1), `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/selection.py` | 1258 | 28 | 26 | 0 | 0 | 2 | `src/engine/steps/selection.rs` (2), `src/engine/end_phase.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/spells.py` | 328 | 14 | 14 | 0 | 0 | 0 | `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1), `src/engine/steps/spells.rs` (1) |
| `engine/steps/utility.py` | 1087 | 52 | 52 | 0 | 0 | 0 | `src/engine/steps/utility.rs` (2), `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/topology.py` | 564 | 23 | 23 | 0 | 0 | 0 | `src/engine/active.rs` (1), `src/engine/topology.rs` (1) |
| `engine/validation.py` | 28 | 1 | 1 | 0 | 0 | 0 | - |
| `engine/validation_actions.py` | 254 | 4 | 4 | 0 | 0 | 0 | `src/engine/rules.rs` (2), `src/engine/steps/utility.rs` (1) |
| `engine/validation_displacement.py` | 214 | 6 | 6 | 0 | 0 | 0 | `src/engine/rules.rs` (1) |
| `engine/validation_effects.py` | 205 | 10 | 10 | 0 | 0 | 0 | `src/engine/active.rs` (2) |
| `engine/validation_movement.py` | 90 | 2 | 2 | 0 | 0 | 0 | `src/engine/rules.rs` (1) |
| `engine/validation_targeting.py` | 74 | 2 | 2 | 0 | 0 | 0 | `src/engine/active.rs` (1) |
| `engine/validation_terrain.py` | 238 | 5 | 5 | 0 | 0 | 0 | - |
| `engine/validation_types.py` | 55 | 4 | 4 | 0 | 0 | 0 | - |
| `main.py` | 18 | 0 | 0 | 0 | 0 | 0 | - |
| `scripts/arien_effects.py` | 738 | 0 | 0 | 0 | 0 | 0 | `src/effects/arien.rs` (1) |
| `scripts/bain_effects.py` | 835 | 7 | 7 | 0 | 0 | 0 | `src/effects/bain.rs` (1) |
| `scripts/brogan_effects.py` | 900 | 0 | 0 | 0 | 0 | 0 | `src/effects/brogan.rs` (1) |
| `scripts/brynn_effects.py` | 703 | 18 | 18 | 0 | 0 | 0 | `src/effects/brynn.rs` (1) |
| `scripts/check_card_items.py` | 75 | 3 | 1 | 0 | 2 | 0 | - |
| `scripts/cordelia_effects.py` | 771 | 13 | 6 | 0 | 7 | 0 | - |
| `scripts/cutter_effects.py` | 744 | 13 | 13 | 0 | 0 | 0 | `src/effects/cutter.rs` (1) |
| `scripts/demo_step_engine.py` | 66 | 1 | 0 | 0 | 1 | 0 | - |
| `scripts/dodger_effects.py` | 954 | 12 | 12 | 0 | 0 | 0 | `src/effects/dodger.rs` (1), `src/engine/filters/hex.rs` (1) |
| `scripts/emmitt_effects.py` | 828 | 6 | 6 | 0 | 0 | 0 | `src/effects/emmitt.rs` (1), `src/engine/context.rs` (1) |
| `scripts/garrus_effects.py` | 665 | 10 | 10 | 0 | 0 | 0 | `src/effects/garrus.rs` (1) |
| `scripts/gydion_effects.py` | 883 | 3 | 3 | 0 | 0 | 0 | `src/effects/gydion.rs` (1), `src/engine/context.rs` (1) |
| `scripts/hanu_effects.py` | 612 | 15 | 15 | 0 | 0 | 0 | `src/effects/hanu.rs` (1), `src/engine/context.rs` (1) |
| `scripts/ignatia_effects.py` | 949 | 32 | 32 | 0 | 0 | 0 | `src/effects/ignatia.rs` (1) |
| `scripts/migrate_shares.py` | 66 | 1 | 1 | 0 | 0 | 0 | - |
| `scripts/min_effects.py` | 924 | 4 | 4 | 0 | 0 | 0 | `src/effects/min.rs` (1), `src/engine/context.rs` (1) |
| `scripts/misa_effects.py` | 723 | 11 | 11 | 0 | 0 | 0 | `src/effects/misa.rs` (1) |
| `scripts/mortimer_effects.py` | 1091 | 18 | 18 | 0 | 0 | 0 | `src/effects/mortimer.rs` (1) |
| `scripts/mrak_effects.py` | 524 | 11 | 11 | 0 | 0 | 0 | `src/effects/mrak.rs` (1) |
| `scripts/nebkher_effects.py` | 884 | 2 | 2 | 0 | 0 | 0 | `src/effects/nebkher.rs` (1), `src/engine/context.rs` (1) |
| `scripts/playtest.py` | 1324 | 43 | 8 | 0 | 35 | 0 | - |
| `scripts/razzle_effects.py` | 614 | 13 | 13 | 0 | 0 | 0 | `src/effects/razzle.rs` (1), `src/engine/context.rs` (1) |
| `scripts/replay.py` | 73 | 1 | 1 | 0 | 0 | 0 | - |
| `scripts/rogue_effects.py` | 108 | 0 | 0 | 0 | 0 | 0 | - |
| `scripts/rowenna_effects.py` | 1073 | 3 | 3 | 0 | 0 | 0 | `src/effects/rowenna.rs` (1) |
| `scripts/sabina_effects.py` | 841 | 3 | 3 | 0 | 0 | 0 | `src/effects/sabina.rs` (1) |
| `scripts/silverarrow_effects.py` | 740 | 8 | 8 | 0 | 0 | 0 | `src/effects/silverarrow.rs` (1) |
| `scripts/snorri_effects.py` | 904 | 19 | 19 | 0 | 0 | 0 | `src/effects/snorri.rs` (1), `src/engine/context.rs` (1) |
| `scripts/swift_effects.py` | 693 | 15 | 15 | 0 | 0 | 0 | `src/effects/swift.rs` (1) |
| `scripts/takahide_effects.py` | 726 | 16 | 16 | 0 | 0 | 0 | `src/effects/takahide.rs` (1) |
| `scripts/tali_effects.py` | 717 | 13 | 13 | 0 | 0 | 0 | `src/effects/tali.rs` (1), `src/engine/context.rs` (1) |
| `scripts/tigerclaw_effects.py` | 1111 | 0 | 0 | 0 | 0 | 0 | `src/effects/tigerclaw.rs` (1) |
| `scripts/trinkets_effects.py` | 722 | 13 | 13 | 0 | 0 | 0 | `src/effects/trinkets.rs` (1), `src/engine/context.rs` (1) |
| `scripts/ursafar_effects.py` | 1182 | 3 | 3 | 0 | 0 | 0 | `src/effects/ursafar.rs` (1), `src/engine/rules.rs` (1) |
| `scripts/wasp_effects.py` | 898 | 0 | 0 | 0 | 0 | 0 | `src/effects/wasp.rs` (1) |
| `scripts/whisper_effects.py` | 1418 | 0 | 0 | 0 | 0 | 0 | `src/effects/whisper.rs` (1) |
| `scripts/widget_effects.py` | 667 | 11 | 11 | 0 | 0 | 0 | `src/effects/widget.rs` (1) |
| `scripts/wuk_effects.py` | 805 | 16 | 16 | 0 | 0 | 0 | `src/effects/wuk.rs` (1) |
| `scripts/xargatha_effects.py` | 731 | 0 | 0 | 0 | 0 | 0 | `src/effects/xargatha.rs` (1) |
| `server/__init__.py` | 1 | 0 | 0 | 0 | 0 | 0 | - |
| `server/admin.py` | 54 | 4 | 4 | 0 | 0 | 0 | `server/src/config.rs` (1) |
| `server/app.py` | 231 | 6 | 6 | 0 | 0 | 0 | `server/src/logging.rs` (1), `server/src/cors.rs` (1) |
| `server/auth.py` | 52 | 3 | 1 | 0 | 2 | 0 | - |
| `server/bot_factory.py` | 263 | 7 | 1 | 0 | 6 | 0 | - |
| `server/bot_models.py` | 129 | 6 | 6 | 0 | 0 | 0 | - |
| `server/bots.py` | 1208 | 25 | 3 | 0 | 22 | 0 | `server/src/live/bot_side.rs` (1) |
| `server/bounded_compute.py` | 384 | 13 | 0 | 0 | 13 | 0 | - |
| `server/bug_reports.py` | 195 | 13 | 13 | 0 | 0 | 0 | `server/src/bugs.rs` (1) |
| `server/draft_registry.py` | 79 | 6 | 6 | 0 | 0 | 0 | `server/src/draft_registry.rs` (1) |
| `server/draft_ws.py` | 144 | 5 | 5 | 0 | 0 | 0 | `server/src/draft_ws.rs` (1) |
| `server/errors.py` | 104 | 8 | 8 | 0 | 0 | 0 | `src/engine/session.rs` (1) |
| `server/game_logger.py` | 299 | 21 | 20 | 0 | 1 | 0 | - |
| `server/map_paths.py` | 26 | 3 | 3 | 0 | 0 | 0 | - |
| `server/models.py` | 271 | 35 | 35 | 0 | 0 | 0 | - |
| `server/overrides.py` | 191 | 12 | 12 | 0 | 0 | 0 | `server/src/overrides.rs` (1) |
| `server/player_names.py` | 32 | 1 | 1 | 0 | 0 | 0 | - |
| `server/rate_limit.py` | 108 | 9 | 9 | 0 | 0 | 0 | `server/src/rate_limit.rs` (1) |
| `server/registry.py` | 473 | 20 | 20 | 0 | 0 | 0 | - |
| `server/replay.py` | 868 | 35 | 35 | 0 | 0 | 0 | `server/src/verify.rs` (1), `src/engine/replay.rs` (1) |
| `server/result_logging.py` | 25 | 1 | 1 | 0 | 0 | 0 | `server/src/textlog.rs` (1) |
| `server/routes_bug_reports.py` | 80 | 4 | 4 | 0 | 0 | 0 | `server/src/live.rs` (1), `server/src/rest_bugs.rs` (1) |
| `server/routes_draft.py` | 381 | 22 | 22 | 0 | 0 | 0 | `server/src/registry.rs` (1), `server/src/rest_draft.rs` (1) |
| `server/routes_games.py` | 612 | 15 | 15 | 0 | 0 | 0 | `server/src/live/rest_side.rs` (1), `server/src/rest_replay.rs` (1), `server/src/rest_game.rs` (1) |
| `server/routes_heroes.py` | 20 | 2 | 2 | 0 | 0 | 0 | - |
| `server/routes_overrides.py` | 137 | 4 | 4 | 0 | 0 | 0 | `server/src/history.rs` (1) |
| `server/routes_replays.py` | 231 | 8 | 8 | 0 | 0 | 0 | `server/src/replays.rs` (1), `server/src/rest_replay.rs` (1) |
| `server/routes_shares.py` | 134 | 5 | 5 | 0 | 0 | 0 | `server/src/rest_replay.rs` (1) |
| `server/share_bake.py` | 101 | 1 | 1 | 0 | 0 | 0 | `server/src/shares.rs` (1) |
| `server/share_mint.py` | 130 | 6 | 6 | 0 | 0 | 0 | `server/src/shares.rs` (1) |
| `server/shares.py` | 581 | 25 | 23 | 0 | 2 | 0 | `server/src/shares.rs` (1) |
| `server/time_control.py` | 844 | 28 | 28 | 0 | 0 | 0 | `src/engine/clock/timed.rs` (1), `src/engine/clock.rs` (1) |
| `server/visibility.py` | 269 | 9 | 9 | 0 | 0 | 0 | `src/domain/visibility.rs` (1) |
| `server/workers.py` | 121 | 7 | 0 | 0 | 7 | 0 | - |
| `server/ws.py` | 1280 | 26 | 26 | 0 | 0 | 0 | `src/engine/session.rs` (2), `server/src/live.rs` (1) |

Total: a=1666, b=0, c=165, d=23.

#### Still to port (b) and dead (d), by module

**`domain/hex.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `parse_hex_key` | 24 | 9 | d | no reference in `src/` |

**`domain/input.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `InputResponse.from_legacy` | 335 | 26 | d | no caller |

**`domain/models/unit.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `Hero.get_effective_initiative` | 113 | 11 | d | no reference in `src/` |
| `Hero.return_card_to_deck` | 304 | 10 | d | no caller (Takahide cites the name only in a comment) |
| `Hero.initialize_state` | 315 | 20 | d | no reference in `src/` |

**`domain/state.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `GameState.get_markers_on_hero` | 257 | 3 | d | no reference in `src/` |
| `GameState.awaiting_input_type` | 537 | 8 | d | no caller |

**`engine/effect_manager.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `EffectManager.deactivate_effects_by_card` | 364 | 8 | d | no caller (comment only) |
| `EffectManager.activate_effect_by_id` | 374 | 6 | d | no caller (comment only) |
| `EffectManager.deactivate_effect_by_id` | 382 | 6 | d | no caller (comment only) |

**`engine/map_logic.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `count_enemies` | 116 | 24 | d | no reference in `src/` |

**`engine/persistence.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `load_all_games` | 156 | 16 | d | no reference in `src/` |

**`engine/rules.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `validate_attack_target` | 435 | 43 | d | no reference in `src/` |

**`engine/stats.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `_count_matching_units` | 330 | 4 | d | no reference in `src/` |

**`engine/steps/combat.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `RespawnMinionStep` | 1123 | 69 | d | nobody builds the step (the game uses `RespawnMinionAtHexStep`) |
| `RespawnMinionStep.resolve` | 1133 | 59 | d | nobody builds the step |

**`engine/steps/effects.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `CancelEffectsStep` | 453 | 105 | d | only the docstring example builds the step |
| `CancelEffectsStep.resolve` | 474 | 46 | d | only the docstring example builds the step |
| `CancelEffectsStep._get_effect_origin` | 521 | 5 | d | only the docstring example builds the step |
| `CancelEffectsStep._get_scope_origin` | 527 | 8 | d | only the docstring example builds the step |
| `CancelEffectsStep._get_zone_for_hex` | 553 | 5 | d | only the docstring example builds the step |

**`engine/steps/selection.py`**

| Symbol | Line | Lines | Class | Note |
|---|---|---|---|---|
| `AskConfirmationStep` | 746 | 36 | d | only a Python test builds the step |
| `AskConfirmationStep.resolve` | 757 | 25 | d | only a Python test builds the step |

### `not_ported!` in Rust

30 points that still abort the game (the `not_ported!` is what is left to port; the server isolates the game).

| Place | Message | Who validates beforehand, or how to get there |
|---|---|---|
| `src/effects/mod.rs:428` | "value aura with a count filter with no translation" | hero data: the same test checks that every aura of the 32 ready heroes has a fixed bonus or a translated filter |
| `src/effects/mod.rs:540` | "effect {id}: build_steps" | effect with no arm: `tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and fails if any lands here; the beta hero does not count (`hero_is_ready`, which `POST /games`, the draft and the replay check) |
| `src/effects/mod.rs:581` | "effect {id}: build_defense_steps" | effect with no arm: `tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and fails if any lands here; the beta hero does not count (`hero_is_ready`, which `POST /games`, the draft and the replay check) |
| `src/effects/mod.rs:590` | "effect {id}: build_on_block_steps" | effect with no arm: `tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and fails if any lands here; the beta hero does not count (`hero_is_ready`, which `POST /games`, the draft and the replay check) |
| `src/effects/mod.rs:604` | "effect {id}: should_offer_passive" | effect with no arm: `tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and fails if any lands here; the beta hero does not count (`hero_is_ready`, which `POST /games`, the draft and the replay check) |
| `src/effects/mod.rs:613` | "effect {id}: on_ultimate_unlocked" | effect with no arm: `tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and fails if any lands here; the beta hero does not count (`hero_is_ready`, which `POST /games`, the draft and the replay check) |
| `src/effects/mod.rs:628` | "effect {id}: get_passive_steps" | effect with no arm: `tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and fails if any lands here; the beta hero does not count (`hero_is_ready`, which `POST /games`, the draft and the replay check) |
| `src/effects/mod.rs:697` | "effect {id}: get_action_prevention_reason" | effect with no arm: `tests/effect_arms.rs` calls each hook of each card of the 32 ready heroes and fails if any lands here; the beta hero does not count (`hero_is_ready`, which `POST /games`, the draft and the replay check) |
| `src/effects/trinkets.rs:38` | "Trinkets card without Trinkets in the game" | invariant: only Trinkets' hand has these cards, and the Turret is born with her (`State::turret`); no effect passes a card from one hero to another |
| `src/engine/active.rs:969` | "CreateEffectStep with no actor (source_id \"system\")" | invariant: only a hero card builds the step, with the hero as the actor; the override's `force_actor` only accepts a hero (the overrides fuzz did not get here in 8,000 games) |
| `src/engine/combat.rs:96` | "attack bonus with {v:?}" | invariant: the bonus keys only receive an integer or a boolean from the steps; the context never comes from outside |
| `src/engine/end_phase.rs:559` | "ResolveDisplacementStep of a non-minion" | invariant: the displaced list at the end of the round only has minions |
| `src/engine/end_phase.rs:1181` | "RespawnMinionAtHexStep of a non-hero" | invariant: a hero card step (Dodger, Gydion), with the hero as the actor |
| `src/engine/filters/mod.rs:423` | "context key {k} with value {v:?} where an entity was expected" | invariant: the entity keys only receive `Val::Entity`; the answer of whoever plays goes first through the `SelectStep` validation (`REJECT_ANSWERS_OUTSIDE_THE_OFFER`) |
| `src/engine/filters/mod.rs:508` | "fast travel of a non-hero" | invariant: the filter is only built by hero cards (Fast Travel, Clear) with the hero as the actor |
| `src/engine/steps/cards.rs:1459` | "ResolveCardTextStep with no registered effect ({})" | embedded data: the cards of the ready heroes have an effect (checked by `tests/effect_arms.rs`); only Brynn's ultimate does not have one, and it is never played |
| `src/engine/steps/markers.rs:143` | "PlaceTokenStep to outside the board" | invariant: the tile comes from board candidates (`SelectStep` revalidates the answer against them) |
| `src/engine/steps/markers.rs:206` | "token of a non-hero" | invariant: the token's owner is the hero who acts |
| `src/engine/steps/markers.rs:262` | "MoveTokenStep to outside the board" | invariant: the tile comes from board candidates (`SelectStep` revalidates the answer against them) |
| `src/engine/steps/markers.rs:415` | "PlaceMarkerStep with no one acting (\"system\")" | invariant: only a hero card builds the step, with the hero as the actor |
| `src/engine/steps/markers.rs:985` | "PlaceTurretStep without Trinkets in the game" | invariant: only Trinkets' card builds the step, and the Turret is born with her |
| `src/engine/steps/movement.rs:187` | "key {k} with {v:?} where a tile was expected" | invariant: the tile keys only receive `Val::Hex` from the selection steps |
| `src/engine/steps/movement.rs:195` | "displacement with no one acting (\"system\")" | invariant: the displacement comes from a hero card, with the hero as the actor |
| `src/engine/steps/movement.rs:255` | "MoveUnitStep to outside the board" | invariant: the tile comes from board candidates (`SelectStep` revalidates the answer against them) |
| `src/engine/steps/movement.rs:480` | "MinePathChoiceStep with no actor" | invariant: the mine path is the choice of a hero who moves |
| `src/engine/steps/movement.rs:705` | "push distance {v:?}" | invariant: the distance keys only receive an integer from the steps |
| `src/engine/steps/selection.rs:382` | "SelectStep with no hero acting" | invariant: every `SelectStep` is from a hero card; `force_actor` only accepts a hero |
| `src/engine/steps/selection.rs:589` | "MultiSelectStep of {:?}" | Python also handles `HEX` (the board tiles), but the 14 `MultiSelectStep` builds of the cards only use unit or unit-or-token; a card step, nothing from outside builds it |
| `src/engine/steps/selection.rs:659` | "MultiSelectStep of a non-hero" | invariant: a hero card step, with the hero as the actor |
| `src/engine/steps/utility.rs:605` | "MayRepeatOnceStep of a non-hero" | invariant: a hero card step, with the hero as the actor |

### Python rules versions

Python carries the rules version in the log (`rules_version`) and keeps the path of each old version; Rust only plays `12` (`ReplayError::Rules` for the others). A log recorded in a lower version does not open in Rust.

| Gate | Version | What changes (Python's comment) | Where it is read |
|---|---|---|---|
| `REPERFORM_OFFERS_REPLACEMENT` | 1 | Fast Travel / Clear may replace a re-performed primary | `engine/steps/cards.py:1772`, `engine/steps/cards.py:1930` |
| `ATTACK_IMMUNITY_COVERS_WHOLE_ACTION` | 2 | Attack immunity covers every effect of the attack | `engine/effect_manager.py:129`, `engine/filters_units.py:323`, `engine/rules.py:327` |
| `HURRY_UP_INITIATIVE_OVERRIDE` | 3 | Hurry Up! overrides Initiative only while the card is unresolved | `engine/steps/cards.py:95`, `engine/steps/cards.py:121` |
| `TARGET_DEFEAT_LOG` | 4 | "if the target is (not) defeated" reads the defeat log, not block_succeeded | `scripts/hanu_effects.py:506`, `scripts/tali_effects.py:603`, `scripts/tali_effects.py:654`, `scripts/ursafar_effects.py:560` |
| `EMPTY_MEANS_NOT_OBSTACLE` | 5 | a space that counts as an obstacle for the performer is not empty | `scripts/dodger_effects.py:102` |
| `TOKENS_CANNOT_CROSS_MINES` | 6 | mines are passable only for units, not a moved token like Pyro | `engine/validation_terrain.py:183` |
| `THIS_TURN_OUTLASTS_END_OF_TURN` | 7 | "this turn" effects apply during end-of-turn triggers | `engine/phases.py:487` |
| `SIGILS_BIRD_SINGLE_TARGET_PROMPT` | 8 | Rune Sigils' bird offers adjacent units and minions together | `scripts/snorri_effects.py:814` |
| `ROLLING_STONE_SKIPS_DENIED_SPACES` | 9 | Rolling Stone's budget skips spaces that count as obstacles | `engine/filters_geometry.py:470` |
| `SHARED_ACTION_LIFECYCLE` | 10 | forced moves and hand-built repeats are full actions | `engine/steps/movement.py:1873`, `engine/steps/utility.py:398`, `scripts/bain_effects.py:532`, `scripts/bain_effects.py:670` (+5) |
| `TOKENS_BLOCK_HERO_RESPAWN` | 11 | a token blocks hero respawn; only minions clear it | `engine/steps/combat.py:1031` |
| `CHARGE_ANCHOR_IS_TARGETABLE` | 12 |  | `engine/filters_composite.py:141`, `engine/filters_composite.py:154` |

<!-- varredura:fim -->

<!-- cobertura:inicio -->
### Coverage of the rule lines (`coverage.py`)

Rule lines (executable statements in `engine/`, `domain/`, the heroes' `scripts/`, `server/` and `draft/`): **23109**. Executed by some recording: **20563** (89.0%). Not executed: **2546**.

| Class | Lines | What it is |
|---|---|---|
| 1 | 564 (version 4; 445 in version 5; **373** in version 6, see "Batch D (version 6)") | reachable rule, no proof: never exercised (needs a new game, test or probe) |
| 1? | 0 | candidate for 1, no verdict yet (should be 0) |
| 2 | 61 | beta (Cordelia) |
| 3 | 1613 | guard, dead code or unreachable in version 12 |
| 4 | 308 | tool or AI only |

By area:

| Area | Lines | Not executed | % |
|---|---|---|---|
| `domain/` | 2378 | 183 | 7.7 |
| `draft/` | 311 | 5 | 1.6 |
| `engine/` | 10913 | 1436 | 13.2 |
| `scripts/` | 4571 | 132 | 2.9 |
| `server/` | 4936 | 790 | 16.0 |

By module (only those with an unexecuted line):

| Module | Lines | Executed | 1 | 1? | 2 | 3 | 4 |
|---|---|---|---|---|---|---|---|
| `engine/steps/cards.py` | 1252 | 1031 | 31 | 0 | 34 | 156 | 0 |
| `engine/steps/combat.py` | 1045 | 872 | 14 | 0 | 0 | 159 | 0 |
| `server/bots.py` | 448 | 298 | 0 | 0 | 0 | 0 | 150 |
| `engine/steps/movement.py` | 897 | 772 | 19 | 0 | 0 | 106 | 0 |
| `server/registry.py` | 281 | 162 | 85 | 0 | 0 | 34 | 0 |
| `server/replay.py` | 385 | 269 | 36 | 0 | 0 | 41 | 39 |
| `engine/filters_geometry.py` | 474 | 390 | 13 | 0 | 0 | 71 | 0 |
| `engine/steps/effects.py` | 365 | 282 | 8 | 0 | 0 | 75 | 0 |
| `engine/steps/utility.py` | 591 | 519 | 17 | 0 | 0 | 55 | 0 |
| `server/shares.py` | 286 | 217 | 6 | 0 | 0 | 63 | 0 |
| `engine/filters_hex.py` | 488 | 425 | 16 | 0 | 0 | 47 | 0 |
| `engine/rules.py` | 325 | 269 | 21 | 0 | 0 | 35 | 0 |
| `engine/steps/markers.py` | 476 | 421 | 10 | 0 | 0 | 45 | 0 |
| `engine/steps/selection.py` | 608 | 561 | 12 | 0 | 0 | 35 | 0 |
| `engine/filters_units.py` | 319 | 274 | 1 | 0 | 0 | 29 | 15 |
| `server/ws.py` | 707 | 664 | 27 | 0 | 0 | 16 | 0 |
| `server/bounded_compute.py` | 167 | 128 | 0 | 0 | 0 | 0 | 39 |
| `engine/steps/pieces.py` | 297 | 259 | 17 | 0 | 0 | 21 | 0 |
| `server/time_control.py` | 444 | 406 | 11 | 0 | 0 | 27 | 0 |
| `domain/input.py` | 165 | 130 | 11 | 0 | 0 | 24 | 0 |
| `domain/models/unit.py` | 189 | 154 | 5 | 0 | 0 | 30 | 0 |
| `domain/state.py` | 386 | 351 | 8 | 0 | 0 | 27 | 0 |
| `server/bot_factory.py` | 113 | 78 | 0 | 0 | 0 | 0 | 35 |
| `engine/phases.py` | 266 | 232 | 6 | 0 | 0 | 28 | 0 |
| `engine/session.py` | 200 | 173 | 9 | 0 | 0 | 18 | 0 |
| `engine/persistence.py` | 73 | 47 | 11 | 0 | 0 | 15 | 0 |
| `engine/validation_effects.py` | 102 | 77 | 8 | 0 | 0 | 17 | 0 |
| `server/bug_reports.py` | 113 | 88 | 1 | 0 | 0 | 24 | 0 |
| `engine/map_logic.py` | 107 | 84 | 0 | 0 | 0 | 23 | 0 |
| `engine/stats.py` | 243 | 220 | 11 | 0 | 0 | 12 | 0 |
| `domain/hex.py` | 143 | 121 | 10 | 0 | 0 | 12 | 0 |
| `server/routes_games.py` | 293 | 271 | 10 | 0 | 0 | 12 | 0 |
| `engine/effect_manager.py` | 173 | 152 | 2 | 0 | 0 | 19 | 0 |
| `engine/validation_actions.py` | 124 | 104 | 15 | 0 | 0 | 5 | 0 |
| `scripts/cordelia_effects.py` | 153 | 133 | 0 | 0 | 20 | 0 | 0 |
| `domain/models/card.py` | 179 | 161 | 5 | 0 | 0 | 13 | 0 |
| `engine/steps/spells.py` | 152 | 134 | 10 | 0 | 0 | 8 | 0 |
| `server/app.py` | 143 | 125 | 6 | 0 | 0 | 12 | 0 |
| `server/game_logger.py` | 144 | 126 | 7 | 0 | 0 | 11 | 0 |
| `server/routes_replays.py` | 104 | 88 | 9 | 0 | 0 | 7 | 0 |
| `engine/handler.py` | 132 | 117 | 8 | 0 | 0 | 7 | 0 |
| `engine/overrides.py` | 340 | 325 | 8 | 0 | 0 | 7 | 0 |
| `engine/validation_terrain.py` | 121 | 106 | 4 | 0 | 0 | 11 | 0 |
| `server/draft_ws.py` | 84 | 70 | 2 | 0 | 0 | 12 | 0 |
| `domain/card_knowledge.py` | 129 | 116 | 0 | 0 | 0 | 0 | 13 |
| `engine/map_loader.py` | 178 | 165 | 0 | 0 | 0 | 13 | 0 |
| `engine/steps/reactions.py` | 181 | 168 | 1 | 0 | 0 | 12 | 0 |
| `engine/filters_cards.py` | 86 | 74 | 2 | 0 | 0 | 10 | 0 |
| `scripts/dodger_effects.py` | 204 | 192 | 1 | 0 | 0 | 11 | 0 |
| `scripts/tali_effects.py` | 155 | 144 | 0 | 0 | 0 | 11 | 0 |
| `scripts/tigerclaw_effects.py` | 143 | 132 | 2 | 0 | 0 | 9 | 0 |
| `server/rate_limit.py` | 68 | 58 | 6 | 0 | 0 | 4 | 0 |
| `server/workers.py` | 47 | 37 | 0 | 0 | 0 | 0 | 10 |
| `engine/validation_displacement.py` | 68 | 59 | 0 | 0 | 0 | 9 | 0 |
| `scripts/min_effects.py` | 170 | 161 | 1 | 0 | 0 | 8 | 0 |
| `domain/views.py` | 172 | 164 | 0 | 0 | 7 | 1 | 0 |
| `engine/setup.py` | 138 | 130 | 3 | 0 | 0 | 5 | 0 |
| `engine/topology.py` | 141 | 133 | 0 | 0 | 0 | 8 | 0 |
| `server/routes_overrides.py` | 68 | 60 | 6 | 0 | 0 | 2 | 0 |
| `engine/effects.py` | 149 | 142 | 1 | 0 | 0 | 6 | 0 |
| `engine/steps/phases.py` | 208 | 201 | 4 | 0 | 0 | 3 | 0 |
| `scripts/gydion_effects.py` | 173 | 166 | 1 | 0 | 0 | 6 | 0 |
| `scripts/rogue_effects.py` | 21 | 14 | 0 | 0 | 0 | 0 | 7 |
| `scripts/takahide_effects.py` | 163 | 156 | 0 | 0 | 0 | 7 | 0 |
| `server/admin.py` | 21 | 14 | 5 | 0 | 0 | 2 | 0 |
| `domain/board.py` | 77 | 71 | 1 | 0 | 0 | 5 | 0 |
| `engine/filters_base.py` | 33 | 27 | 0 | 0 | 0 | 6 | 0 |
| `engine/filters_composite.py` | 91 | 85 | 1 | 0 | 0 | 5 | 0 |
| `engine/starting_positions.py` | 113 | 108 | 0 | 0 | 0 | 5 | 0 |
| `engine/validation_targeting.py` | 30 | 25 | 0 | 0 | 0 | 5 | 0 |
| `scripts/ignatia_effects.py` | 247 | 242 | 2 | 0 | 0 | 3 | 0 |
| `scripts/snorri_effects.py` | 223 | 218 | 1 | 0 | 0 | 4 | 0 |
| `server/overrides.py` | 99 | 94 | 0 | 0 | 0 | 5 | 0 |
| `server/routes_shares.py` | 48 | 43 | 0 | 0 | 0 | 5 | 0 |
| `server/share_mint.py` | 70 | 65 | 2 | 0 | 0 | 3 | 0 |
| `domain/models/spell.py` | 41 | 37 | 0 | 0 | 0 | 4 | 0 |
| `engine/validation_movement.py` | 35 | 31 | 3 | 0 | 0 | 1 | 0 |
| `scripts/sabina_effects.py` | 105 | 101 | 0 | 0 | 0 | 4 | 0 |
| `scripts/ursafar_effects.py` | 171 | 167 | 0 | 0 | 0 | 4 | 0 |
| `server/routes_bug_reports.py` | 39 | 35 | 4 | 0 | 0 | 0 | 0 |
| `domain/factory.py` | 17 | 14 | 0 | 0 | 0 | 3 | 0 |
| `draft/service.py` | 156 | 153 | 1 | 0 | 0 | 2 | 0 |
| `engine/step_types.py` | 98 | 95 | 0 | 0 | 0 | 3 | 0 |
| `engine/steps/base.py` | 61 | 58 | 0 | 0 | 0 | 3 | 0 |
| `scripts/bain_effects.py` | 132 | 129 | 0 | 0 | 0 | 3 | 0 |
| `scripts/garrus_effects.py` | 112 | 109 | 0 | 0 | 0 | 3 | 0 |
| `scripts/wasp_effects.py` | 120 | 117 | 1 | 0 | 0 | 2 | 0 |
| `server/errors.py` | 48 | 45 | 0 | 0 | 0 | 3 | 0 |
| `server/visibility.py` | 139 | 136 | 2 | 0 | 0 | 1 | 0 |
| `domain/models/spawn.py` | 22 | 20 | 0 | 0 | 0 | 2 | 0 |
| `draft/modes.py` | 86 | 84 | 0 | 0 | 0 | 2 | 0 |
| `engine/hero_pieces.py` | 21 | 19 | 1 | 0 | 0 | 1 | 0 |
| `scripts/cutter_effects.py` | 116 | 114 | 0 | 0 | 0 | 2 | 0 |
| `scripts/hanu_effects.py` | 114 | 112 | 0 | 0 | 0 | 2 | 0 |
| `scripts/nebkher_effects.py` | 128 | 126 | 0 | 0 | 0 | 2 | 0 |
| `scripts/silverarrow_effects.py` | 110 | 108 | 0 | 0 | 0 | 2 | 0 |
| `scripts/swift_effects.py` | 128 | 126 | 0 | 0 | 0 | 2 | 0 |
| `scripts/widget_effects.py` | 127 | 125 | 0 | 0 | 0 | 2 | 0 |
| `server/draft_registry.py` | 55 | 53 | 1 | 0 | 0 | 1 | 0 |
| `server/share_bake.py` | 25 | 23 | 0 | 0 | 0 | 2 | 0 |
| `domain/models/marker.py` | 37 | 36 | 1 | 0 | 0 | 0 | 0 |
| `domain/time_control.py` | 248 | 247 | 0 | 0 | 0 | 1 | 0 |
| `engine/probe.py` | 57 | 56 | 0 | 0 | 0 | 1 | 0 |
| `scripts/arien_effects.py` | 86 | 85 | 0 | 0 | 0 | 1 | 0 |
| `scripts/brogan_effects.py` | 85 | 84 | 0 | 0 | 0 | 1 | 0 |
| `scripts/emmitt_effects.py` | 159 | 158 | 0 | 0 | 0 | 1 | 0 |
| `scripts/misa_effects.py` | 109 | 108 | 0 | 0 | 0 | 1 | 0 |
| `scripts/mortimer_effects.py` | 194 | 193 | 0 | 0 | 0 | 1 | 0 |
| `scripts/razzle_effects.py` | 150 | 149 | 0 | 0 | 0 | 1 | 0 |
| `scripts/whisper_effects.py` | 106 | 105 | 0 | 0 | 0 | 1 | 0 |
| `scripts/wuk_effects.py` | 141 | 140 | 0 | 0 | 0 | 1 | 0 |
| `scripts/xargatha_effects.py` | 83 | 82 | 0 | 0 | 0 | 1 | 0 |
| `server/bot_models.py` | 42 | 41 | 0 | 0 | 0 | 1 | 0 |
| `server/map_paths.py` | 14 | 13 | 0 | 0 | 0 | 1 | 0 |
| `server/player_names.py` | 13 | 12 | 0 | 0 | 0 | 1 | 0 |
| `server/routes_draft.py` | 207 | 206 | 0 | 0 | 0 | 1 | 0 |

#### Class 1: reachable rule never exercised

196 functions, 564 lines (apart from each one's defense lines, counted in class 3).

| Function | Unexec./total | Lines | Note |
|---|---|---|---|
| `server/registry.py::GameRegistry.unload_idle_finished_games` | 17/22 | 322-332,336-345 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `engine/validation_actions.py::ActionValidationMixin.can_repeat_action` | 15/26 | 234-248,254 | reachable, no proof: the hero with no piece of its own (234-254: Razzle, `piece_supply > 0`, who acts through pieces); the effect that prevents the repeat (213-224) was checked in `situacoes-acao`. No Razzle card repeats the action (those that repeat are Min's, Tigerclaw's and the `MayRepeat*Step`s), so only an override builds the case; Rust's `can_repeat_action_pieces` remains unchecked |
| `server/registry.py::GameRegistry.remove` | 14/16 | 203-216,218 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/registry.py::GameRegistry.cleanup_stale_games` | 14/17 | 394-395,397-399,401-406,411-412,415-416,418 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/replay.py::cleanup_old_replays` | 14/21 | 848-849,851-868 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline |
| `server/registry.py::GameRegistry._load_unloaded` | 12/18 | 164,166-181 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/ws.py::game_ws` | 11/225 | 921-923,991,1016,1020,1040-1041,1116,1154,1201-1202,1260,1266 | reachable, no proof: nonexistent game closes with 4004 (921-923), `POINTER` with `target_hero_id` and `zone` (1040-1041), clock expired on the move (1116, 1154) and out-of-order message errors (991, 1016, 1020, 1201-1202, 1260-1266) |
| `domain/hex.py::Hex._round` | 10/11 | 248-251,253-256,258-259 | rounding of the fractional hex (line of sight and diagonal range); Rust redoes it with integers. To reach it: a straight-line or line-of-sight filter with a fractional point |
| `server/registry.py::GameRegistry._delete_unjoined_files` | 10/16 | 372-374,376-387 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/replay.py::ReplayRecorder.restore_from_save` | 10/16 | 207-218 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline |
| `server/routes_games.py::pass_turn` | 9/22 | 388,400-408 | reachable, no proof: `PASS` with an expired clock (388) and the happy path of `pass` through REST (400-408) |
| `engine/handler.py::_clear_to_pending_combat` | 8/25 | 154-155,160-163,167,169-172 | reachable, no proof: aborting the action with the combat already on the stack: discards the steps up to the combat; the search found no card that builds the case (primary defense with a mandatory step and no candidate); Rust's `clear_to_pending_combat` remains unchecked |
| `engine/rules.py::validate_movement_path` | 8/36 | 114,117,124-125,155,162-163,165,167-168,173-174 | reachable, no proof: path with an obstacle passable by token and an obstacle destination (114-174) |
| `server/replay.py::_apply_decision` | 7/51 | 771-772,774-776,785,788,794,819,821-822,824-825,828,830 | reachable, no proof: the log decisions that the probe does not record (`timer_timeout`, `ov_patch`, `ov_unstick`, `ov_rewind`) when the log is redone by the replay. To reach it: open `/replays/{id}/state` of a game with those decisions |
| `engine/rules.py::_entity_team` | 6/11 | 197-200,202-203 | reachable, no proof: team of a piece by its owner and of a hero by its id (197-203) |
| `engine/stats.py::_matches_affects_filter` | 6/31 | 102,124,130,135-136,138-139,141 | reachable, no proof: aura `affects`: allies, enemies, all heroes, all minions |
| `engine/steps/cards.py::CountCardsStep.resolve` | 6/28 | 1464-1465,1474-1475,1479-1480,1483,1486-1489,1491 | reachable, no proof: counting cards in hand, in the deck and played (only the discard was counted) |
| `engine/steps/combat.py::RespawnMinionAtHexStep._resolve_lane_bound` | 6/49 | 1323,1334-1335,1345-1346,1365-1366,1373-1376 | reachable, no proof: two-lane map with a minion of another lane in limbo (1345-1346, 1364-1367, 1373-1376); none of the 6 maps built it |
| `engine/steps/pieces.py::RazzleMirroredPushStep.resolve` | 6/42 | 249,254,267,273,277,284-285 | reachable, no proof: Razzle's mirrored push (249-285) |
| `server/app.py::_cleanup_loop` | 6/13 | 70-75,78-80 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/routes_replays.py::_get_cursor` | 6/23 | 111-113,115-116,123 | reachable, no proof: cursor reused when the log only grew (111-116) and cache eviction (123) |
| `server/ws.py::_expire_override` | 6/16 | 823,829-835 | reachable, no proof: out-of-order or malformed client message, or override expiry. To reach it: room probe (`sala-dif-*`) with the case |
| `engine/session.py::GameSession._determine_winner` | 5/14 | 429-437 | reachable, no proof: winner by the life counters (the whole function never runs: the end by counter comes by another path) |
| `engine/stats.py::get_computed_stat` | 5/95 | 169,229,239,262,279,286,323-325 | reachable, no proof: `minimum_result` floor that cuts the bonus (323-325) and conditional bonuses |
| `engine/steps/movement.py::MinePathChoiceStep._get_moving_unit_id` | 5/8 | 647-651 | reachable, no proof: who moves coming from `unit_key` |
| `engine/steps/utility.py::ComputeDistanceStep.resolve` | 5/29 | 306,310-311,314-315,322-323,325,328-329,332-333 | reachable, no proof: distance to a literal hex or to another unit (322-333) |
| `engine/steps/utility.py::ApplyAfterAttackCardTextStep.resolve` | 5/45 | 1029,1038,1058,1071-1076 | reachable, no proof: target recorded as the defender (1071-1076) |
| `server/admin.py::require_admin` | 5/10 | 48-54 | reachable, no proof: server branch that the probes do not reach (disk error, TTL, another game's token). To reach it: directed error probe |
| `server/registry.py::GameRegistry._managed_from_save` | 5/18 | 288-289,293-299 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/registry.py::GameRegistry.expire_unjoined_games` | 5/14 | 360-361,364-366,368 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `domain/input.py::InputRequest.get` | 4/5 | 205-208 | reachable, no proof: `request.get(key, default)`, dictionary-style access to the request |
| `engine/persistence.py::delete_game_save` | 4/7 | 176-181 | reachable, no proof: JSON save of the state, from Python (Rust keeps the log, `servidor-rust.md` 5.2). unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline |
| `engine/phases.py::uncommit_card` | 4/25 | 137,141,148,152-154,157 | reachable, no proof: undoing the card out of phase, of a missing hero or the second pending card (152-157) |
| `engine/rules.py::find_reachable_hexes` | 4/34 | 33,57,68,80-81 | reachable, no proof: range with no free neighbors and an obstacle in the way |
| `engine/steps/combat.py::ReturnMinionToZoneStep.resolve` | 4/40 | 2055,2061,2105-2106,2123-2124 | reachable, no proof: with no legal destination and an invalid hex it asks again |
| `engine/steps/markers.py::PlaceTurretStep.resolve` | 4/26 | 796,800,807-808,812,814 | reachable, no proof: owner coming from the context and an occupied tile |
| `engine/steps/movement.py::MoveUnitStep.resolve` | 4/93 | 71,77,84-85,97-98,110,117,127-130 | reachable, no proof: movement blocked by validation (`move_validation`), with an abort if mandatory |
| `engine/steps/movement.py::ResolveDisplacementStep.resolve` | 4/65 | 1667,1680,1720,1740,1745-1746,1763-1764 | reachable, no proof: tile chosen in the displacement and no room in the zone (1680-1764) |
| `engine/validation_effects.py::EffectValidationMixin._matches_affects_filter` | 4/34 | 139,145,177-180,182 | reachable, no proof: effect `affects`: all heroes and all minions |
| `engine/validation_terrain.py::TerrainValidationMixin.is_passable_token` | 4/18 | 197-201 | reachable, no proof: passable `token_pool` token (`token.is_passable`) |
| `server/game_logger.py::delete_game_logs` | 4/6 | 295-299 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline |
| `server/rate_limit.py::CreationLimiter._maybe_sweep` | 4/7 | 75-78 | reachable, no proof: the limiter's sweep after growing |
| `server/routes_overrides.py::_decision_label` | 4/34 | 70,82,93-94 | reachable, no proof: decision labels `pass`, hidden card and read failure |
| `server/time_control.py::_apply_planning_timeout` | 4/31 | 368,386-389 | reachable, no proof: planning deadline exhausted: the hero passes the turn (386-389) |
| `server/ws.py::broadcast` | 4/5 | 399-402 | reachable, no proof: standalone broadcast (`broadcast`), with no caller in the probes' routes |
| `domain/input.py::InputOption.from_value` | 3/12 | 116-117,123 | reachable, no proof: an option built from a hex in a dict or from a value that is not text (the steps' options already arrive ready) |
| `domain/input.py::InputRequest.to_dict` | 3/48 | 261,308-309 | reachable, no proof: `valid_hexes` and `options` of the request in the legacy form |
| `domain/models/card.py::Card.get_base_stat_value` | 3/22 | 289,294,296,315 | reachable, no proof: base value of `RADIUS` and of the card's movement and attack actions |
| `domain/state.py::GameState.get_performing_card` | 3/16 | 656-658,663 | reachable, no proof: finding the card in play by the context's `card_id` |
| `engine/filters_geometry.py::MaxEmptySpacesInLineFilter.apply` | 3/27 | 447,451,453,455,459,463-464,469,475 | reachable, no proof: origin through `origin_key`, line that passes through an obstacle tile (`is_obstacle`) |
| `engine/filters_geometry.py::SpaceBehindEmptyFilter.apply` | 3/25 | 496,502-503,505,507,511,516,524 | reachable, no proof: origin through `origin_key` or through the actor |
| `engine/filters_hex.py::AdjacentToTerrainFilter.apply` | 3/20 | 307,318-319,323-324 | reachable, no proof: tile next to terrain and a candidate in another form |
| `engine/filters_hex.py::AdjacentToObstaclesFilter.apply` | 3/21 | 351,355,368-369 | reachable, no proof: candidate as a `Hex` and a neighbor that is an obstacle |
| `engine/filters_hex.py::AdjacentSpawnPointFilter.apply` | 3/29 | 546-547,550,579-580 | reachable, no proof: candidate as an entity id and a neighbor with a spawn point |
| `engine/overrides.py::_detach_card` | 3/20 | 426-428 | reachable, no proof: taking the card out of the turn's extra card slot |
| `engine/persistence.py::save_game` | 3/18 | 79,81-83 | reachable, no proof: JSON save of the state, from Python (Rust keeps the log, `servidor-rust.md` 5.2). unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline |
| `engine/persistence.py::load_game` | 3/4 | 98-100 | reachable, no proof: JSON save of the state, from Python (Rust keeps the log, `servidor-rust.md` 5.2). unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline |
| `engine/steps/cards.py::SetCardInitiativeStep._overwrite_until_end_of_turn` | 3/7 | 143-145,147-149 | reachable, no proof: initiative rewritten until the end of the turn (effect with a duration) |
| `engine/steps/cards.py::ResolvePreActionDiscardStep.resolve` | 3/45 | 334,340,345,349-352,360,362,366,386,390 | reachable, no proof: Disruptor with no card to discard defeats the hero; `abort_on_defeat` |
| `engine/steps/cards.py::PerformCardActionStep.resolve` | 3/72 | 2020,2026,2029,2041-2042,2046,2059-2060,2153,2160,2163-2164 | reachable, no proof: card from another slot with no effect, restricted action and the same offer repeated (2160-2164) |
| `engine/steps/effects.py::OfferPassiveStep.resolve` | 3/34 | 703,707,719-720,729-730,733,737 | reachable, no proof: passive granted by another card's effect (`provider_effect`) |
| `engine/steps/effects.py::MarkPassiveUsedStep.resolve` | 3/16 | 836,844-846,850 | reachable, no proof: passive granted by another card's effect (`provider_effect`) |
| `engine/steps/markers.py::PlaceTokenStep.resolve` | 3/45 | 136-137,158,160-162,166,192 | reachable, no proof: a tile with a token already placed reuses the token (`output_key`) |
| `engine/steps/movement.py::TriggerMineStep.resolve` | 3/27 | 761,763,767-768 | reachable, no proof: mines and victim coming from the context |
| `engine/steps/phases.py::FinalizeHeroTurnStep.resolve` | 3/26 | 116,122,131 | reachable, no proof: zeroes the card's `passive_uses_this_turn` and that of the effect that granted the passive (116, 122); line 131 is the beta's (`card_reveal`) |
| `engine/steps/pieces.py::SpawnHeroPieceStep._origin_hex` | 3/6 | 132-134 | reachable, no proof: origin coming from `origin_key` |
| `engine/steps/pieces.py::SpawnHeroPieceStep.resolve` | 3/28 | 178-179,207,210 | reachable, no proof: invalid spawn tile for the piece asks again |
| `engine/steps/selection.py::SelectStep.resolve` | 3/159 | 155,158,349,384-385 | reachable, no proof: metadata of the chosen card and an answer that does not convert |
| `engine/steps/selection.py::MultiSelectStep.resolve` | 3/39 | 560-561,566-567,582,586,606,621,624 | reachable, no proof: selection filled in beforehand, invalid answer and mandatory abort |
| `engine/steps/selection.py::ResolveTieBreakerStep.resolve` | 3/64 | 802,827-828,847,863,881,884 | reachable, no proof: tie with a single team represented and an unknown winner |
| `engine/steps/spells.py::WishSequenceStep.resolve` | 3/20 | 159,173-174,179 | reachable, no proof: the Wish sequence (grimoire owner and allowed spells) |
| `engine/steps/utility.py::CheckUnitTypeStep.resolve` | 3/18 | 632-634,641-642,644-645 | reachable, no proof: expected type `MINION` and unknown type (false default) |
| `engine/steps/utility.py::CombineBooleanContextStep.resolve` | 3/12 | 674-675,677-678 | reachable, no proof: `OR` operation and unknown operation (`AND` default) |
| `engine/validation_effects.py::EffectValidationMixin._get_zone_for_hex` | 3/5 | 127-130 | reachable, no proof: zone of the tile of a zone-scope effect |
| `engine/validation_movement.py::MovementValidationMixin.can_move` | 3/28 | 55,60,73,84 | reachable, no proof: denied action and an effect that prevents the movement (84) |
| `server/game_logger.py::GameLogger.close` | 3/4 | 282-284 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline |
| `server/replay.py::ReplayCursor.seek` | 3/14 | 731-733 | reachable, no proof: server branch that the probes do not reach (disk error, TTL, another game's token). To reach it: directed error probe |
| `server/shares.py::share_for_game` | 3/24 | 566-568,571 | reachable, no proof: index of the existing share that fails to write (566-571) |
| `server/time_control.py::timed_rest_mutation` | 3/20 | 707,709,715,717,721,723 | reachable, no proof: clock in the REST move routes (same as `routes_games.py`) |
| `domain/models/unit.py::Hero.swap_cards.get_loc` | 2/11 | 220,227 | reachable, no proof: locating the card in the discard and outside any pile |
| `domain/state.py::GameState.unify_card_references` | 2/26 | 474,485 | reachable, no proof: revalidation of the state after an override: `extra_turn_card` and `pending_second_cards` |
| `domain/state.py::GameState.get_card_by_id` | 2/23 | 611,616-617 | reachable, no proof: finding the ultimate by id |
| `engine/effect_manager.py::EffectManager.create_effect` | 2/26 | 106,112 | reachable, no proof: effect with a board origin (`origin_id`) and with a barrier (`barrier_origin_id`) |
| `engine/filters_cards.py::CardsInContainerFilter.apply` | 2/21 | 97,107-108,110 | reachable, no proof: `DECK` container of the card filter |
| `engine/filters_geometry.py::FarthestEmptyAdjacentFilter.apply` | 2/25 | 332,336,338,340,346 | reachable, no proof: origin through `origin_key` or through the actor |
| `engine/filters_geometry.py::ClearLineOfSightFilter.apply` | 2/39 | 618,623,627,631,634,638-639,644 | reachable, no proof: origin coming from the context's `origin_key` instead of the actor |
| `engine/filters_hex.py::TerrainFilter.apply` | 2/8 | 277,284 | reachable, no proof: candidate that is not a tile (`return self.is_terrain`) |
| `engine/filters_hex.py::HasEmptyNeighborFilter.apply` | 2/16 | 677-678,680,693 | reachable, no proof: candidate as a `Hex` instead of an id |
| `engine/overrides.py::_apply_end_turn` | 2/11 | 782-783 | reachable, no proof: override `end_turn`: resets the context and pushes `FindNextActorStep` |
| `engine/phases.py::commit_card` | 2/41 | 35-36,40-41,48,50,53,58,62-64,75,80,86-88 | reachable, no proof: `COMMIT_CARD` out of phase, missing hero, third card or after passing (warnings and `ValueError`) |
| `engine/session.py::GameSession.rollback` | 2/23 | 153,159,161-163 | reachable, no proof: undo with no snapshot raises `ValueError` (REST 400, WS `ERROR`) |
| `engine/session.py::GameSession.reapply_rollback_flag` | 2/16 | 339,341-343,345,347,350 | reapplies the undo after reloading the game from the save; server restart path |
| `engine/setup.py::GameSetup.create_game` | 2/37 | 146,155,160 | reachable, no proof: seed derived from the id when no `seed` comes (146, 155) and a map with no lane (160) |
| `engine/steps/cards.py::ForceDiscardOrDefeatStep.resolve` | 2/27 | 586,590,595,617-618 | reachable, no proof: killer coming from the context (`killer_key`) |
| `engine/steps/cards.py::ResolveCardStep.resolve` | 2/63 | 744,909,911 | reachable, no proof: defense card played in place of the action (909-911) |
| `engine/steps/cards.py::SwapCardStep.resolve.find_card` | 2/8 | 972-974 | reachable, no proof: finding the turn's card by id |
| `engine/steps/cards.py::SwapWithDeckCardStep._resolve_hero` | 2/9 | 1032,1034,1036 | reachable, no proof: hero coming from `hero_key` or from the actor |
| `engine/steps/combat.py::_token_on_hex` | 2/6 | 991-992 | reachable, no proof: token on the spawn tile |
| `engine/steps/combat.py::RestoreSpentLifeCounterStep.resolve` | 2/21 | 2231,2235,2237,2239,2243,2246 | reachable, no proof: hero coming from `hero_key` or from the actor |
| `engine/steps/effects.py::CreateEffectStep.resolve.resolve_steps` | 2/15 | 168-169 | reachable, no proof: steps nested inside the effect's steps (168-169) |
| `engine/steps/markers.py::PlaceTokensInLineStep.resolve` | 2/41 | 545,550,552,559,562 | reachable, no proof: origin from `origin_key` or from the actor |
| `engine/steps/movement.py::MinePathChoiceStep.resolve` | 2/43 | 656-657,663-664,670-671,675-676,693-694,704 | reachable, no proof: with no mine on the path and a malformed choice it asks again |
| `engine/steps/pieces.py::RazzleMirroredPushStep._preview_push` | 2/25 | 402,406,413,415,425-426,431 | reachable, no proof: preview of Razzle's mirrored push (402-431) |
| `engine/steps/pieces.py::RemoveHeroPieceStep.resolve` | 2/26 | 512,541-542 | reachable, no proof: Razzle with a single piece and an invalid removal (512, 541-542) |
| `engine/steps/spells.py::CastSpellStep._caster_id` | 2/9 | 51,53,55 | reachable, no proof: caster coming from `caster_key` or from the actor |
| `engine/steps/spells.py::RemovePreparedSpellsStep._caster_id` | 2/7 | 266,268 | reachable, no proof: caster coming from `caster_key` or from the actor |
| `engine/steps/spells.py::RemovePreparedSpellsStep.resolve` | 2/29 | 290,294,304,324 | reachable, no proof: choice request of the spells to remove (304) and end with events (324) |
| `server/draft_ws.py::draft_ws` | 2/40 | 103-105 | reachable, no proof: WebSocket on a nonexistent draft closes with 4004 |
| `server/registry.py::GameRegistry.get` | 2/8 | 154-156 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/registry.py::GameRegistry.restore_all` | 2/24 | 255,264,268,270-272,279 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/registry.py::GameRegistry._cleanup_orphaned_logs` | 2/15 | 431,439-441 | reachable, no proof: unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline. To reach it: `reiniciar.py` with `GOA2_GAME_TTL_DAYS` and the idle time small, the finished game left stopped and the restart after the deadline |
| `server/routes_bug_reports.py::update_bug_report` | 2/11 | 66-67 | reachable, no proof: nonexistent report (`report=None`) |
| `server/routes_bug_reports.py::delete_bug_report` | 2/7 | 77-78 | reachable, no proof: nonexistent report (`deleted=False`) |
| `server/routes_overrides.py::get_override_history` | 2/14 | 114-115,118 | reachable, no proof: nonexistent game (404) and empty history |
| `server/share_mint.py::_mint_replay_share` | 2/21 | 100-101,105-106,119 | reachable, no proof: failure of the `bake` (422) and of the process pool (500) |
| `server/ws.py::_normalize_ping_target` | 2/52 | 155,173 | reachable, no proof: malformed `POINTER` target (hex off the board, hidden unit). To reach it: room probe with a malformed `POINTER` |
| `server/ws.py::_capture_broadcast` | 2/34 | 297,313 | reachable, no proof: the player whose turn it is goes first (297) and `client_action_id` in the message (313) |
| `domain/board.py::Board.get_zone_for_hex` | 1/7 | 119 | reachable, no proof: the zone of a tile that is in a zone (`return z.id`); a staged game that queries the zone of a battle hex |
| `domain/input.py::selection_value` | 1/11 | 147 | reachable, no proof: an answer that is already a `Hex` comes back as `{q, r, s}` |
| `domain/models/card.py::Card.current_tier` | 1/4 | 110 | reachable, no proof: tier with no upgraded card (`return self.tier`) |
| `domain/models/card.py::Card.current_effect_text` | 1/4 | 149 | reachable, no proof: text with no upgraded card (`return self.effect_text`) |
| `domain/models/marker.py::Marker.get_stat_effects` | 1/8 | 104 | reachable, no proof: marker with a fixed-value effect (`fixed_value`) |
| `domain/models/unit.py::Hero.discard_card` | 1/14 | 192,196 | reachable, no proof: discarding the turn's card (`current_turn_card = None`) |
| `domain/models/unit.py::Hero.swap_cards` | 1/24 | 233,235,251-252 | reachable, no proof: swap with a card that is in the turn card's or the extra's slot |
| `domain/models/unit.py::Hero.retrieve_cards` | 1/11 | 271 | reachable, no proof: picking up the turn's card that is still played |
| `domain/state.py::GameState._set_tile_occupant` | 1/7 | 523 | reachable, no proof: occupant written on the tile |
| `draft/service.py::_ensure_captains` | 1/13 | 68 | reachable, no proof: duplicate captain on the same team after a player leaves |
| `engine/effects.py::_defense_stats_unit_id` | 1/8 | 125 | reachable, no proof: who defends in a defense card played by another (`return defender.id`) |
| `engine/filters_composite.py::CountMatchFilter.apply` | 1/35 | 96,99,115,131 | reachable, no proof: restores the context's origin tile after the nested count |
| `engine/filters_geometry.py::NotInStraightLineFilter.apply` | 1/21 | 111,117,121,131 | reachable, no proof: origin coming from the context's `origin_key` instead of the actor |
| `engine/filters_geometry.py::SameDirectionFromOriginFilter.apply` | 1/33 | 389,391,399,404,408,411,415,421 | reachable, no proof: origin coming from the context's `origin_key` instead of the actor |
| `engine/filters_geometry.py::RelativeDistanceFilter.apply` | 1/29 | 550,554,557,561,564,572 | reachable, no proof: origin coming from the context's `origin_key` instead of the actor |
| `engine/filters_hex.py::ObstacleFilter.apply` | 1/12 | 53 | reachable, no proof: candidate that is not a tile (`return self.is_obstacle`) |
| `engine/filters_hex.py::RangeFilter._resolve` | 1/32 | 466 | reachable, no proof: range with no explicit minimum or maximum |
| `engine/filters_hex.py::SpawnPointTeamFilter.apply` | 1/30 | 626,630,638,649,653,657,662 | reachable, no proof: the other team's spawn point (`return not is_same_team`) |
| `engine/filters_units.py::AdjacentToTokenFilter.apply` | 1/27 | 547,552,556,559 | reachable, no proof: candidate as a `Hex` instead of an id |
| `engine/hero_pieces.py::create_hero_pieces` | 1/12 | 26-27 | reachable, no proof: a piece that already exists is reused (game reloaded from a save) |
| `engine/overrides.py::apply_override_decision` | 1/23 | 93-94 | reachable, no proof: override arguments rejected by Pydantic validation (`invalid_args`) |
| `engine/overrides.py::_apply_move_card` | 1/33 | 503 | reachable, no proof: moving a card to the empty played slot (`played_cards.append(None)`) |
| `engine/overrides.py::_apply_add_effect` | 1/10 | 650-651 | **checked (13/12/2026):** invalid effect payload in the `add_effect` override (`invalid_args`): the `free-effects` fixture sends 34 payloads production refuses (the wrong type, a value outside the enum, a tile that does not close the sum, a bad step) and Rust returns the same code (`server/tests/overrides.rs`; Pydantic's text is compared only up to its prefix) |
| `engine/persistence.py::load_game_payload` | 1/14 | 133 | reachable, no proof: JSON save of the state, from Python (Rust keeps the log, `servidor-rust.md` 5.2). unloading the finished game from memory, cleanup by age (TTL) and reuse of the save, which the restart probe (`reiniciar.py`, already measured) does not reach without waiting for the deadline |
| `engine/rules.py::_controller_id` | 1/6 | 187 | reachable, no proof: token controller by the owner (`owner_id`) |
| `engine/rules.py::can_perform_card_primary` | 1/7 | 385,387 | reachable, no proof: skill-only card (`ActionType.SKILL`) |
| `engine/rules.py::find_reachable_with_mines` | 1/51 | 551,582,584,605 | reachable, no proof: range with an enemy mine in the way (`is_enemy_mine`) |
| `engine/setup.py::_normalize_game_type` | 1/7 | 33-34 | reachable, no proof: `game_type` outside QUICK/LONG raises `ValueError`; Rust checks it in `POST /games` |
| `engine/steps/cards.py::_clear_steps` | 1/6 | 78 | reachable, no proof: clear with no one acting on the board (Rust writes the empty list, fixed in F15; `tests/overrides.rs`) |
| `engine/steps/cards.py::DiscardCardStep.resolve` | 1/47 | 193,201,205,214,250-251,265 | reachable, no proof: discarding the turn's card (`discard_source = current_turn`) |
| `engine/steps/cards.py::DiscardCardStep.resolve._find` | 1/9 | 231,233 | reachable, no proof: finding the card in the turn's slot |
| `engine/steps/cards.py::ResolveCardStep.resolve.compute_option` | 1/14 | 781 | reachable, no proof: defense option (`StatType.DEFENSE`) |
| `engine/steps/cards.py::SwapWithDeckCardStep.resolve` | 1/25 | 1041,1045,1049,1052,1056-1057,1061-1062 | reachable, no proof: card that leaves coming from the context; cards outside the deck or the game |

(46 more smaller functions, in the JSON)

#### Class 2: beta

7 functions, 61 lines.

| Function | Unexec./total | Lines | Note |
|---|---|---|---|
| `engine/steps/cards.py::RevealHandCardStep.resolve` | 20/21 | 1587-1588,1590-1593,1595-1600,1602,1609-1612,1614-1615,1623 | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `engine/steps/cards.py::LoseCoinsStep.resolve` | 14/15 | 1540-1541,1543-1548,1550-1554,1556 | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `scripts/cordelia_effects.py::JinxEffect.should_offer_passive` | 11/12 | 635,645-646,648-651,658,660,662,670 | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `domain/views.py::_build_card_reveal_view` | 7/11 | 480-483,495-496,498 | beta (`is_playtest`): Cordelia only comes in when it is officially released (only Cordelia's `RevealHandCardStep` fills `card_reveal`) |
| `scripts/cordelia_effects.py::WitchingHourEffect.get_action_prevention_reason` | 5/26 | 746,757-760 | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `scripts/cordelia_effects.py::JinxEffect.get_passive_steps` | 3/4 | 680-682 | beta (`is_playtest`): Cordelia only comes in when it is officially released |
| `scripts/cordelia_effects.py::_TroubleBrewingEffect.build_steps` | 1/5 | 524 | beta (`is_playtest`): Cordelia only comes in when it is officially released |

#### Class 3: guard, dead code or unreachable in version 12

427 functions, 1231 lines.

| Function | Unexec./total | Lines | Note |
|---|---|---|---|
| `engine/steps/combat.py::RespawnMinionAtHexStep._resolve_legacy` | 45/46 | 1407-1409,1412-1415,1418-1420,1422-1426,1428-1430,1433-1439,1442,1445-1447,1458,1463-1473,... | legacy: nobody builds the step without `lane_bound=True` (Dodger and Gydion use the lane mode) |
| `engine/steps/combat.py::RespawnMinionStep.resolve` | 33/34 | 1134-1136,1138-1140,1142,1145-1147,1149-1150,1155-1156,1158,1160-1162,1164-1170,1173,1175-... | the class is never built (the game uses `RespawnMinionAtHexStep`) |
| `engine/steps/cards.py::ResolveCardTextStep.resolve` | 25/40 | 662,676,686-688,690,695,697,699-701,703,705-706,708,710-712,714,716-720,722 | the branch is the card without a registered effect; all 618 in the game have one (Rust aborts in a `not_ported!`, which no card reaches) |
| `engine/steps/effects.py::CancelEffectsStep.resolve.effect_matches` | 22/22 | 478-480,482,486,488-489,491-497,499-505,507 | only the docstring example builds the step |
| `engine/map_logic.py::count_enemies` | 17/18 | 120-122,124-130,132-137,139 | no reference in `src/`: dead code |
| `domain/input.py::InputResponse.from_legacy` | 16/17 | 343,345-358,360 | no caller (it only appears in a comment) |
| `engine/rules.py::validate_attack_target` | 14/15 | 450-451,463-464,467-474,476-477 | no reference in `src/`: dead code |
| `engine/steps/movement.py::ForceDefenseCardMovementStep._build_primary_movement_steps` | 14/15 | 1964-1965,1967-1970,1972-1973,1976-1980,1982 | unreachable in version 12: only the legacy path (`rules_version` below `SHARED_ACTION_LIFECYCLE`) builds the forced defense's primary movement; the `defesa-forcada-impedida` of `situacoes-acao` checked the rest |
| `server/shares.py::migrate_share_to_groups` | 14/15 | 447-450,452-453,462,464-467,469-471 | migration of data recorded by an old Python version |
| `engine/persistence.py::load_all_games` | 12/13 | 158-161,163-169,171 | no reference in `src/`: dead code |
| `engine/map_loader.py::load_map` | 11/115 | 147,195-196,198,210,242,256,265-266,269,272 | unreachable in version 12: branch of a custom map (loose obstacle in the JSON, `battle_zones` of an unknown lane): none of the game's 6 maps uses it |
| `engine/steps/effects.py::CancelEffectsStep.resolve` | 11/12 | 475-476,509-514,516-517,519 | only the docstring example builds the step |
| `engine/steps/movement.py::ForceDefenseCardMovementStep.resolve` | 11/41 | 1822,1831,1840-1843,1845,1877,1879,1882-1883 | unreachable in version 12: legacy (`rules_version` below `SHARED_ACTION_LIFECYCLE`): the forced defense's primary movement and the hero and card guard (1822-1883) |
| `engine/steps/combat.py::RespawnHeroStep.resolve` | 10/60 | 1007,1034,1051-1052,1072-1073,1084,1086-1088 | unreachable in version 12: 1034 and 1084-1088 are legacy (before version 11 the token did not block the tile and was cleared on respawn); 1051-1052 (no empty tile) and 1072-1073 (tile that does not build a `Hex`) are guards; the rest was checked in `situacoes-respawn` |
| `engine/steps/movement.py::PushUnitStep.resolve` | 10/116 | 1206,1214-1215,1226,1237-1238,1241-1242,1257,1260 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/selection.py::AskConfirmationStep.resolve` | 10/11 | 758-761,763-764,766-768,770 | only a Python test builds the step |
| `scripts/tali_effects.py::ReignOfWinterEffect.should_offer_passive` | 10/18 | 651,663-664,666-668,673-676 | unreachable in version 12: 651 is a guard and 663-676 only run with `rules_version` below `TARGET_DEFEAT_LOG` |
| `server/shares.py::_ensure_legacy_shares_indexed` | 10/26 | 165,168,174-179,188,194 | migration of data recorded by an old Python version |
| `server/bug_reports.py::_count_replay_decisions` | 9/28 | 61,64,72,75-76,82-85 | guard: an unreadable log or a malformed line: `None`/`continue` |
| `server/draft_ws.py::broadcast_draft` | 9/21 | 62-63,66,69,73-74,76-78 | guard: a socket that dropped at send time is removed from the draft |
| `domain/models/unit.py::Hero.initialize_state` | 8/9 | 321-323,326-327,331-332,334 | no reference in `src/`: dead code |
| `engine/steps/markers.py::MoveTokenStep.resolve` | 8/29 | 893,898,902-903,917-918,927-928 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/movement.py::DirectionalMoveUnitsStep.resolve` | 8/73 | 1507,1511,1518,1524,1545,1563,1570,1572 | defense only (`raise`, empty return, log) or old-version gate |
| `scripts/tigerclaw_effects.py::CloakAndDaggersEffect.get_passive_steps` | 8/37 | 1043,1048,1054,1069,1079-1080,1109,1111 | guard: only guard or legacy (item 5 of "Unchecked rule"); the rest was checked in `situacoes-ultimatos` |
| `server/bug_reports.py::_normalize_decision_index` | 8/11 | 93-100 | migration of data recorded by an old Python version |
| `server/replay.py::_read_log_records` | 8/23 | 148-149,151,153,158,161,163-164 | guard: an unreadable or empty log returns `None`/an empty list |
| `engine/filters_geometry.py::LineBehindTargetFilter.apply` | 7/33 | 47,49,53,57,62,67,73 | guard: missing target, tile or line returns `False`; the input as `Hex` instead of an id is the same computation |
| `engine/steps/cards.py::ConvertCardToItemStep.resolve` | 7/22 | 2433,2437,2442,2446-2447,2451-2452 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/combat.py::DefeatUnitStep.resolve` | 7/91 | 506,520,528,531,537-538,547 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/effects.py::CancelEffectsStep._get_scope_origin` | 7/8 | 528-534 | only the docstring example builds the step |
| `engine/validation_effects.py::EffectValidationMixin._is_card_in_played_state` | 7/8 | 57-59,62-63,65,67 | no reference in `src/`: dead code |
| `scripts/min_effects.py::FlurryOfBlowsEffect.get_passive_steps` | 7/32 | 863,868,874,882,884,887,892 | guard: only guard or legacy (item 5 of "Unchecked rule"); the rest was checked in `situacoes-ultimatos` |
| `server/game_logger.py::GameLogger.__init__` | 7/34 | 39-40,49-53 | special utility method |
| `domain/hex.py::parse_hex_key` | 6/7 | 26,28-32 | no reference in `src/`: dead code |
| `domain/models/unit.py::Hero.return_card_to_deck` | 6/7 | 308-313 | no caller (it only appears in a comment) |
| `domain/state.py::GameState.active_zone_id` | 6/8 | 376-377,381,385-386,390 | unreachable in version 12: property of the old format's single lane (raises `RuntimeError` with more than one lane); the rules use `battle_zones`/`wave_counters` per `lane_id` |
| `domain/state.py::GameState.wave_counter` | 6/8 | 395-396,400,404-405,409 | unreachable in version 12: property of the old format's single lane (raises `RuntimeError` with more than one lane); the rules use `battle_zones`/`wave_counters` per `lane_id` |
| `engine/filters_geometry.py::StraightLinePathFilter.apply` | 6/30 | 202,215,219,228-229,236 | guard: missing origin, destination or line returns `False` |
| `engine/filters_geometry.py::BetweenHexesFilter.apply` | 6/22 | 821,825,830,834,840-841 | guard: missing endpoint or off the line returns `False` |
| `engine/filters_hex.py::FastTravelDestinationFilter._origin` | 6/22 | 805,811,815,819,823,828 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/cards.py::SwapCardStep.resolve` | 6/33 | 952,956,964-965,983-984 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/cards.py::SwapResolvedCardsStep.resolve` | 6/25 | 1228,1236,1240,1245,1256,1262 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/combat.py::ResolveCombatStep.resolve` | 6/45 | 299-301,307-309 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/effects.py::CancelEffectsStep._hex_in_scope` | 6/7 | 537-540,543-544 | only the docstring example builds the step |
| `engine/steps/movement.py::FastTravelStep.resolve` | 6/7 | 483-485,487-488,490 | unreachable in version 12: step marked as obsolete in the code itself; fast travel uses `FastTravelSequenceStep` |
| `engine/steps/movement.py::MoveTowardTargetStep.resolve` | 6/23 | 1134,1141,1146,1153,1157-1158 | guard: with no target, no path or a `ValueError` from the path the step ends |
| `engine/steps/reactions.py::ResolveDefenseTextStep.resolve` | 6/37 | 282,290-291,301-302,342 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/utility.py::ComputeHexStep.resolve` | 6/23 | 924,929,933,938,942,948 | defense only (`raise`, empty return, log) or old-version gate |
| `server/shares.py::bake_share` | 6/22 | 347-352 | guard: half cleanup of the share when the `bake` fails in the middle |
| `server/shares.py::migrate_share_to_groups.render` | 6/6 | 455-460 | migration of data recorded by an old Python version |
| `server/time_control.py::_deadline_worker` | 6/30 | 756,760,787,789,792-793 | guard: a removed game or one with no deadline: `return`; the deadline's error is recorded |
| `server/ws.py::_send_captured_broadcast` | 6/29 | 366-367,370-371,383-384 | guard: a socket that dropped at send time is removed from the room |
| `domain/models/unit.py::Hero.get_effective_initiative` | 5/6 | 118-119,121-123 | no reference in `src/`: dead code |
| `engine/filters_hex.py::HexBatchCompletableFilter.apply` | 5/17 | 108,110,112,118,121 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/rules.py::is_immune_to_actor` | 5/44 | 225,229,232,236,272 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/cards.py::SetCardInitiativeStep.resolve` | 5/17 | 106,110,113,117,124 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/cards.py::RetrieveCardStep.resolve` | 5/41 | 1299,1305,1310,1314,1337 | defense only (`raise`, empty return, log) or old-version gate |
| `engine/steps/cards.py::build_card_action_steps` | 5/32 | 2239-2243 | unreachable in version 12: card without a registered effect: all 618 cards in the game have one (same case as `ResolveCardTextStep`) |
| `engine/steps/combat.py::CheckMinionProtectionStep.resolve` | 5/47 | 788,825,830,833,839 | guard: Tali's Totem saving the minion was checked in `situacoes-protecao`; what remains is a vanished minion, a hero without a token and a token that is not a token or is off the board (788, 825, 830, 833, 839) |
| `engine/steps/effects.py::ScheduleActionControlStep.resolve` | 5/20 | 394,397,405,408,411 | defense only (`raise`, empty return, log) or old-version gate |

(367 more smaller functions, in the JSON)

#### Class 4: tool or AI

44 functions, 308 lines.

| Function | Unexec./total | Lines | Note |
|---|---|---|---|
| `server/bots.py::_maybe_plain_advance` | 32/48 | 798,803,808,831-835,839,841-849,853,855-858,863-868,870-871,873 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::_bot_drive_worker` | 30/76 | 485,502,510,521,523,525,544-545,550,554-556,560,564,566,570,591-594,599-602,620-621,632-63... | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bot_factory.py::agent_for_spec` | 21/52 | 106,108,114,116-117,120,125-126,130,132,138,143,150,152-153,167-170,212,230 | AI, covered in `docs/pesquisa/bot-no-rust.md` |
| `server/bounded_compute.py::bounded_inspect_next_decision` | 21/63 | 294-301,309,319-323,330,340-344,350 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the bot's search processes |
| `server/bots.py::_apply_bot_decision` | 20/53 | 678,684,687,691,710-711,715,722-723,732-733,737,744-745,752-755,759,762 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::auto_ready_bot_heroes` | 17/23 | 1066,1071-1076,1080,1085-1092,1097 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::cancel_all_bot_tasks` | 16/29 | 1141-1143,1145,1159,1164-1165,1175-1176,1179,1183-1186,1197,1203 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `engine/filters_units.py::is_attack_immune_to_actor` | 15/16 | 265-266,268-269,274-284 | only `automata/` (AI) calls it |
| `server/replay.py::load_clock_telemetry` | 13/14 | 412-414,416-425 | tool: only `scripts/replay.py` (and the clock telemetry for analysis) uses it; no route calls it |
| `server/replay.py::replay_game` | 13/14 | 497-498,500-502,505-507,510-512,514,516 | tool: only `scripts/replay.py` (and the clock telemetry for analysis) uses it; no route calls it |
| `server/bots.py::_is_decision_still_valid` | 11/31 | 181,185,189,194,197,204,207,209,211,217,219 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bot_factory.py::_runtime_requirements` | 8/9 | 57,62-63,65-69 | AI, covered in `docs/pesquisa/bot-no-rust.md` |
| `server/bots.py::start_bot_lifecycle` | 7/21 | 1007,1014,1021,1027,1029,1032,1034 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bounded_compute.py::bounded_inspect_next_decision.release` | 6/11 | 252-253,260-263 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the bot's search processes |
| `server/replay.py::verify_replay` | 6/24 | 534-535,549-550,569-570 | Python's internal diagnostic (reopens the log at the end of the game and only writes to the error log); no effect on any route's answer |
| `domain/card_knowledge.py::_ordinary_hypotheses` | 5/31 | 81,90,99,109,116 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the draw of the hidden hand (`determinize`) |
| `server/bot_factory.py::_resolve_artifact_reference` | 5/7 | 48-50,52-53 | AI, covered in `docs/pesquisa/bot-no-rust.md` |
| `server/bounded_compute.py::get_compute_semaphore` | 5/12 | 83-87 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the bot's search processes |
| `server/workers.py::_discard_heavy_pool` | 5/6 | 71-74,78 | AI, covered in `docs/pesquisa/bot-no-rust.md`: warm-up of the search processes |
| `scripts/rogue_effects.py::VenomStrikeEffect.get_steps` | 4/5 | 41,43-44,46 | Python test hero (outside the hero registry; only `tests/` creates it) |
| `server/bots.py::_record_replay` | 4/15 | 311,318-319,321 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/replay.py::verify_replay_in_background._run` | 4/10 | 613-614,618,625 | Python's internal diagnostic (reopens the log at the end of the game and only writes to the error log); no effect on any route's answer |
| `server/workers.py::run_heavy` | 4/11 | 94-95,101-102 | AI, covered in `docs/pesquisa/bot-no-rust.md`: warm-up of the search processes |
| `domain/card_knowledge.py::_matches_reveals` | 3/16 | 154-156 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the draw of the hidden hand (`determinize`) |
| `server/bots.py::_log_action_specific` | 3/14 | 357,364-365 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bounded_compute.py::reset_bounded_compute_metrics` | 3/4 | 64-66 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the bot's search processes |
| `server/bounded_compute.py::_fallback_inspect` | 3/6 | 180-181,187 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the bot's search processes |
| `server/replay.py::verify_replay_in_background` | 3/10 | 603,606-607 | Python's internal diagnostic (reopens the log at the end of the game and only writes to the error log); no effect on any route's answer |
| `domain/card_knowledge.py::_owner_commitments` | 2/9 | 213,216 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the draw of the hidden hand (`determinize`) |
| `domain/card_knowledge.py::build_public_card_knowledge` | 2/23 | 250,257 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the draw of the hidden hand (`determinize`) |
| `scripts/rogue_effects.py::RogueSkillGoldEffect.get_steps` | 2/3 | 86,88 | Python test hero (outside the hero registry; only `tests/` creates it) |
| `server/bots.py::_registry_still_owns` | 2/5 | 462-463 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::_is_runnable_for_bots` | 2/9 | 909,915 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `domain/card_knowledge.py::enumerate_static_loadout_hypotheses` | 1/6 | 185 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the draw of the hidden hand (`determinize`) |
| `scripts/rogue_effects.py::SlipperyGroundEffect.get_steps` | 1/2 | 65 | Python test hero (outside the hero registry; only `tests/` creates it) |
| `server/bot_factory.py::get_or_build_agents` | 1/13 | 244 | AI, covered in `docs/pesquisa/bot-no-rust.md` |
| `server/bots.py::_snapshot_pending_request` | 1/6 | 123 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::_ApplyDecisionOutcome.stale` | 1/2 | 245 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::_ApplyDecisionOutcome.failed` | 1/2 | 249 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::_log_result` | 1/16 | 273 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::schedule_bot_drive` | 1/11 | 942 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bots.py::schedule_bot_drive._clear_reference` | 1/7 | 965 | AI, covered in `docs/pesquisa/bot-no-rust.md` (the `random` one is already in `server/src/bots.rs`) |
| `server/bounded_compute.py::_timeout_for_owner` | 1/6 | 113 | AI, covered in `docs/pesquisa/bot-no-rust.md`: the bot's search processes |
| `server/workers.py::prewarm_heavy_pool` | 1/2 | 112 | AI, covered in `docs/pesquisa/bot-no-rust.md`: warm-up of the search processes |

<!-- cobertura:fim -->
