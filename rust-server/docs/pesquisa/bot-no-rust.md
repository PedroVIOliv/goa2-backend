# The bot in Rust: design

> Version 17 · 10/12/2026 · styles evolve by selection (`evolve`): each hero of a game is dealt a style from a population, the better half survives and breeds; the first run (12 styles, 15 generations of 2,000 games) did not get past the brawler: its champion ties it alone (49%), and loses to it inside the classic search (41%); the people are a comparison, not a target (Jonathan, 10/12) (section 9).

> Version 16 · 09/12/2026 · the league's "the simulation does not advance" stall was the engine's: a hero who has not acted yet and loses his turn card (Mrak's discard shield, Emmitt's Time Capsule) hung the resolution in a live game too, and Python hangs the same way; fixed in `resolve_next_action`, the four seeds play and the 3v3 classic league reran with 0 failed in 1,152 games (section 9).
>
> Version 15 · 09/12/2026 · the rule of thumb's style is data (`goa2_bot::Style`: 30 weights in one table, `Style::default()` is today's rule of thumb to the bit; presets `brawler`, `farmer`, `pusher`, `cautious`; `Style::sampled`) the league (`league`) plays styles against each other with a behaviour table, and the human yardstick (`human_benchmark`) asks a bot what it would pick at every decision a person made in recorded games: new section 9.
>
> Version 14 · 09/12/2026 · B12 done (two parts, both only in the Rust; Python is untouched). **The hidden-card draw** (`goa2_bot::determinize`) **keeps what the perspective sees on the table**: Python's draw took off the table a card the hero had played face up in 833 of 4,879 recorded calls (777 lost a card, 56 reordered the discard pile), a defect the Rust had copied on purpose to draw the same; it is fixed on 09/12/2026 and the 4,879 calls now change nothing the perspective sees (3,634 of them have a card on the table); the expected values of `oculto-jogos.jsonl.gz` were recorded again from the Rust (1,008 calls changed) and the search proofs against Python (proofs 1 to 3, the search agent, the hybrid leaf) stayed equal, because no draw moves in their games. **The live server's bots share one set of text notebooks per game** (`Memos`), as the generator's agent does: policy, root prior, decision, network leaf and fallback of every bot hero. The 30-in-60 gate after the fix is 55/60 (B10: 54/60) and the 600-game run against the classic search is a **mirror**, 328/600 (54.7%, interval 50.7% to 58.6%; B10: 315/600), with no conclusion about strength (the lock makes both sides play the rule of thumb); rulers and recipes are in `docs/construcao.md` ("What B12 delivered" and "B12 on the benchmark"); section 8 has the slice (the former B12, the batch evaluator, is now B13).
>
> Version 13 · 09/12/2026 · B10 done (the game generator, `goa2_bot::generate` and the `gerar` and `portao` binaries: the production agent is one hybrid `SearchBot` per team with the Rust network, it plays and writes the `.npz` and `meta.json` that Python training reads unchanged, with threads, resume, a broken game recorded in `falhas.jsonl` and memory bounded by construction; PyTorch training reads what Rust generates and trains on it (200 CPU steps, held-out loss drops); 30-in-60 gate: 54/60 (the generator's search) and 52/60 (the `d2_vs_heuristic.py` search); a long run of 1,500 games on 4 threads with no failure, at 2,110 games/hour and a 174 MB peak; one PC core does 356, 973-1,084 and 521-562 games/hour at 1v1, 2v2 and 3v3 (157x to 238x Python on the same seeds); the rule of thumb's text notebooks, process-global in Python, became one table per game (`Memos`), which took the Python production games that come out identical from 104 to 124 of 158; a stack overflow (radius aura vs topology) was fixed in the engine; `portao --opponent classic` is the pairwise strength yardstick (300-pair yardstick: the h3-b agent won 315 of 600 against the classic material search, 52.5%, 95% interval 48.5% to 56.5%); **scope changed by Jonathan's decision on 09/12: Rust is the reference for the bot and generation, the check against Python stays as a record**): numbers in sections 3.6 and 3.7, sections 8 and "Not confirmed" updated.
>
> Version 12 · 09/12/2026 · B11b done, Rust only (the live server's `ismcts` plays with the network: `GOA2_HYBRID_VALUE_MODEL`, 1 to 8 workers, weights loaded once per process and a pool that lends the network's scratch, a server that refuses to start without the model or with a wrong digest, an input cap of 2,048 records and 12,288 edges on by default; the server decides move by move equal to the crate's `SearchBot` with the hybrid leaf called directly, and the whole games of hybrid bots finish with no fallback; 8 games at the same time in 36.7 MB on the PC and from 59 to 168 MB on the Mac, flat, the peak follows the search threads and not the decisions; a 200-simulation decision with the network in 0.44 s on the PC and 0.29 s on the Mac against 0.08 s for material). Jonathan's decision (09/12): the bot stopped being compared with Python (the rules, the API, the events and the views stay in parity); `search.artifact`, `GOA2_COMPACT_VALUE_MODEL` and `leaf_mode: "immediate"` become intentional differences and B11c was cancelled: `docs/construcao.md`, sections 4.4 and 8, and `docs/pesquisa/servidor-rust.md`.
>
> Version 11 · 09/12/2026 · B11a done (the `SearchBot`, the live server's `ismcts` agent with the multi-worker search in threads, plays Python's games decision by decision: 368 decisions of the recorder and, on the server, 4 whole games with 1,222 search decisions with 1 and 2 workers, 0 differences; `heuristic` and `ismcts` play on the Rust server with the bounded decision and Python's fallbacks; the 9-simulation decision takes 4 to 6 ms on the Rust server against 1.4 to 1.8 s in Python; 8 games at the same time in 32 MB; the leaf's immediate edge (`leaf_mode: "immediate"`) is left for B11c): `docs/construcao.md` and section 8. Version 10 · 09/12/2026 · B9 done (the hybrid leaf, `goa2_bot::search::HybridLeaf`: the leaf's rule of thumb plays up to the stable frontier and Rust's network gives the score; proof 2 with the real frontier, 357 decisions and 1,268 leaves, 0 differences and the leaf's generator in the same words as Python's, and proof 3 with Rust's network, 0 different moves out of 357; the value translation reads straight from the `State`, 48 to 58 µs and 0 allocations against 221 to 262 µs and 1,990, tensors equal bit by bit; network scratch 1.4 to 2.1 MB per thread from 1x1 to 5x5, with a proposed input cap for the Pi; 41 to 79 decisions per second against 0.4 to 1.4 in Python, from 53× to 92×, and the network becomes the leaf's time: 86% to 98%): proofs, memory and benchmark in section 3.7, sections 3.3, 3.5, 4.4, 6.1 and 8 updated. Version 9 · 09/12/2026 · B8 done (the search, `goa2_bot::search`, checks against Python decision by decision, bit by bit: 307 decisions and 1,828 simulations of the 5 games with the material score, 0 differences, and 357 decisions of the 5 with the network and the recorded leaf, 0 differences; a loop brings the decision down with an error, as Python brings the game down; the tree has at most simulations + 1 nodes, 33 nodes and a 76 KiB peak in 32 simulations at 3v3, and nothing grows; 262 to 4,165 simulations per second against 1.4 to 10.4 in Python, from 177× to 467×, with the bottleneck in the rule of thumb, not in the search): proof, benchmark and memory in section 3.7, sections 3.5, 6.1 and 8 updated. Version 8 · 09/12/2026 · B7 done (the hidden draw, `goa2_bot::determinize`, draws the same as Python and leaves the generator at the same position in 6,707 recorded calls, 1v1, 2v2 and 3v3, with the hypotheses' fallback paths and Emmitt's "I'm done"; 64,770 draws per second against 518, 125×, without growing; the "what the hero sees" rule is a single one, `visibility::card_visible_to`, with the second card fixed; the server's `random` bot uses the `RandomBot`'s choices): proof, benchmark and memory in section 3.7, sections 6.1 and 8 updated. Version 7 · 09/12/2026 · B4 done (the translation of the position for the network checks bit by bit against what Python records: 2,372 rows of 9 games, 467,452 tensors; and Rust translates without error, with the row count of `meta.json`, another 17 games; 4,346 move translations per second against 24.6 in Python, 177×, still with the view in JSON, which is half the time and almost all the allocations): proof and benchmark in section 3.7, sections 3.3 and 8 updated. Version 6 · 09/12/2026 · B3 done (the whole rule of thumb: answers to the engine's 13 request types, rehearsals and upgrade; guided, it checks score by score, in 64 bits, the 3,136 request decisions of 16 games and, loose, it plays the 16 by the seed alone with the move list equal to Python's; 23.3 games per second against Python's 0.033, 709×, in 13.3 MB against 902 MB): proof, benchmark and memory in section 3.7, section 8 updated. Version 5 · 09/12/2026 · B5 and B6 done (the hand-written network checks against PyTorch on the 536 rows of B0, at 8.9e-6 on the move and 7.7e-7 on the value, and evaluates in 1.2 to 1.4 ms against PyTorch's 18 to 20; the `.npz` and the `meta.json` come out of Rust and Python reads them and trains on them): benchmark and check in section 4.5, sections 3.4, 4.1, 4.3, 4.4, 5 and 8 updated. Version 4 · 09/12/2026 · B3 part 1 done (the rule of thumb's planning checks against Python score by score, 64 bits, in 629 decisions; M3 and M4 (a) and (b) delivered, plus the deck's public knowledge, which was B7's): proof and benchmark in section 3.7, table 6.1 and section 8 updated. Version 3 · 09/12/2026 · B2 and M2 done (driver, random bot equal to Python's and a stop before a step; the bot became the `bot/` crate): material and benchmark of the random bot in section 3.7, M1 checked with B0's games, section 8 updated. Version 2 · 09/12/2026 · redone against today's engine (32 heroes, requests, events and views already checked): table 6.1 and slices M1 to M4 with the file and the function of each item, the reference moves to `bd1adbe` (the search now skips the root that the rule of thumb already decided, section 2), B0 and B1 done (section 3.7). Version 1 · 07/12/2026: the hot path measured in Python, what to port, how to check, the network on the three targets, the interface with the engine, the decisions and the slice plan.

Design of the bot's hot part in Rust (search, rule of thumb, translation of the position for the network, the network and the generation of games), before turning devs loose on it.

**Sources.** The reference's code (`/var/www/html/goa2/goa2-backend.wt/ludoroo-ai`; `automata/...` and `goa2/...` paths are relative to `src/` there). Version 1 read commit `dc95744`; version 2 records and checks against `bd1adbe` (the worktree's HEAD on 09/12: the first new commit, `6f73357`, touches `automata/search/ismcts/engine.py`, `strategy.py` and `training/native_generation.py`; the other two only `docs/`; the rules, `src/goa2`, are identical to `dc95744`'s). Also the reference's `docs/ia/bot-goa2-por-dentro.md`, this repository's Rust engine (version 1 read `4577b32`; version 2, `main`'s `18ab20b`) and tickets 03, 05 and 07. The Rust file and function names cited in section 6.1 are those of 09/12.

**How I measured.** Everything on the PC, on cpus 4-7,12-15, with `nice 19`, while the production generation occupied cpus 0-3,8-11. The scripts stayed out of git; what each one does is in "How I measured", at the end. What I did not confirm in the code or by measurement is marked **not confirmed**; what is my own arithmetic is marked **estimate**.

## Summary

1. **Production today** is step 2: `gen1_selfplay_npz --hybrid --iterations 9 --parent runs/gen1/h3-b-model`. At each move, the search runs 9 simulations of 2 rounds with the rule of thumb playing for everyone, and the network gives the score at the end of each one.
2. **Where the time goes (measured):** 94% in the search. Inside it, the engine advancing rules is ~38% of the total, the rule of thumb ~32% (with what it asks of the engine) and the leaf ~20% (translation 10%, network 7%). Recording the training rows is 3%.
3. **Finding about production:** with 9 simulations, the lock never lets the search go against the rule of thumb. In 91 of 91 measured decisions the move stayed among the rule of thumb's favorites; in 53 of them the favorite was unique and the 9 simulations changed nothing (decision 4).
4. **Port:** the game loop, the rule of thumb, the search with the lock, the hidden draw, the translation, the network's arithmetic and the recording. It is about 14 thousand of the 46 thousand lines of `src/automata`. **Stays in Python:** the training, the network's definition, the translation tables and the parity-check recorders.
5. **Check:** with games recorded by the production generator itself (seed, move list and tensors), now at 1v1, 2v2 and 3v3 with the 32 heroes (B0, section 3.7). Rule of thumb and search (the hybrid leaf with the stable frontier included, **done in B9**): identical moves, with the same draw as Python. Translation: tensors identical bit by bit (**done in B4**, section 3.7). Network: the same score with a tolerance of 1e-5.
6. **Network:** write the arithmetic by hand in Rust, reading the weights from a simple file. It runs the same on the three machines, does not require touching the Python model and fits with room to spare on the Pi. Graphics card only after measuring.
7. **Exchange format:** does not change. Rust writes the same `.npz` and the same `meta.json`; training reads them unchanged.
8. **The engine needs to gain** (version 2, checked in the code of 09/12): the raw order of the options and the events as data **already exist and are already checked**; the stop before a step (M2) **came in with B2** (09/12); what is missing is a key only for the request's numbers, today tied to the events-and-texts one (M3), and the isolated queries and the hidden draw (M4). Section 8 has the size of each.

## 1. The hot path in Python

### 1.1 What runs at each move

Assembly of the production bot: `automata/training/native_generation.py:726` (`_hybrid_agent`). One agent per team, with three instances of the rule of thumb (`HeuristicAgent`, `live_hints=True`): one that suggests and plays in the simulations, one for the leaf only and one that decides the upgrade. Effective search configuration: 9 iterations, simulation up to 2 round turnovers (`BOUNDED_CONTINUATION`, `cutoff_limit=2`), exploration 1.4, root with weight 1.5 on the suggestion, no deadline.

| Stage | Where | What it does |
|---|---|---|
| Game loop | `automata/harness/game_runner.py:251` (`continue_game`) | asks who decides, calls the bot, applies, observes frontiers, until the end of the game |
| Who decides | `automata/runtime/driver.py:292` (`inspect_next_decision`) | planning (`:532`) or the engine's request (`:598`); filters the upgrade request |
| Bot entry | `automata/agents/ismcts_agent.py:117`, `:157` | builds the legal options and the root; upgrade goes straight to the rule of thumb, without search |
| Search | `automata/search/ismcts/engine.py:2081` (`search`) | validates the root (1 copy of the state), asks for the rule of thumb's suggestion, runs the simulations. A single-option root returns without simulating |
| One simulation | `engine.py:1748` (`_simulate`) | draws the hidden, descends the tree, opens a move, simulates, evaluates, returns the score |
| Hidden draw | `automata/runtime/determinize.py:27` | copies the state; in planning, draws the hand and the played card of each other hero (teammates included) with `goa2/domain/card_knowledge.py`; outside planning it is just the copy |
| 2-round simulation | `engine.py:1597` (`_rollout`) | the rule of thumb plays for everyone (`automata/search/continuation.py:38`) until the round passes start + 2 |
| Rule of thumb | `automata/agents/heuristic_agent.py:201` (`choose_planning`), `:818` (`choose_input`) | scores each card (`score_card` `:215`) or option (`score_option` `:861`) and takes the highest; reads the cards' recipe (`_text_open` `:1545`, `_walk_text` `:1624`) and rehearses on copies of the game |
| Engine | `goa2/engine/session.py:117` (`advance`), `handler.py:48` (`process_stack`), `probe.py:59` (`choice_does_something`) | advances the rules between one decision and the next; the action menu rehearses each option on a copy |
| Leaf | `automata/search/learned.py:154` (`HybridLeaf.evaluate`) | if the position is not a stable frontier, one more copy and the rule of thumb plays to the next one; then translates and calls the network. End of game is worth ±1 without a network |
| Translation | `automata/observation/projector.py:86` → `graph/encoder.py:800` → `models/shared_encoder/schema/feature_schema.py:1246` → `batching.py:612` | player's view → graph (pieces and links) → numbers → batch of 1 |
| Network | `automata/models/shared_encoder/gen1_model.py:264` (`forward_stable_value`) | one call per simulation, batch of 1, 1 thread, only the "who wins" head |
| The lock | `engine.py:401` (`choose_root_action`) | chooses the move: the rule of thumb's favorite, unless there is evidence against it |
| Recording the move | `native_generation.py:516` (`_PlayedRootRecorder.select`) | translates the root (`automata/observation/decision_encoder.py:237`) and records the played move as the target; no network |
| Upgrade | `heuristic_agent.py:1410`, `:2085` (`_upgrade_trial`) | on the real move, each option plays 2 rounds on a copy; becomes a move row with the scores |
| Value rows | `automata/harness/value_boundaries.py:56` → `automata/training/native_npz.py:245` | at each stable frontier, one row per hero who has decided since the previous one; no network |
| Stable ids | `game_runner.py:191` | rewrites the engine's random ids at each move; in Rust it ceases to exist |

The network's move head is not called in the hybrid generation. The network-guided search (`LearnedSearchPolicy`) and the step 3 teacher (`MoveValueTeacher`) exist in the code, but are outside production.

### 1.2 How much it costs

**Real time, with no profiler.** 2v2 LONG game of d2b (seed 400002: Ursafar and Wasp against Tigerclaw and Hanu), 2 rounds, 275.3 s, 128 root decisions (91 with 2 or more options, 819 simulations). The lower slices overlap: each one includes what is inside it.

| Part | Time | Share | Per unit |
|---|---|---|---|
| Search | 258.8 s | 94.0% | 2.84 s per decision with a choice |
| — 2-round simulations, with the leaf | 243.7 s | 88.5% | 0.30 s per simulation |
| — — whole leaf | 53.9 s | 19.6% | 66 ms |
| — — — translation | 28.4 s | 10.3% | 35 ms |
| — — — network | 19.7 s | 7.1% | 24 ms |
| — — — playing to the frontier | 5.8 s | 2.1% | — |
| Rule of thumb (outermost calls, with what it asks of the engine) | 88.7 s | 32.2% | 27 card choices and 90 answers per simulation |
| Engine advancing rules outside the rule of thumb (by difference) | ~105 s | ~38% | — |
| Recording the root's move row | 5.5 s | 2.0% | 43 ms per root |
| Value rows | 2.8 s | 1.0% | 72 ms per frontier |
| Upgrade (rehearsal on the real move and draw in the simulations) | 6.2 s | 2.3% | ~0.3 s per rehearsed option (measured separately, below) |
| Hidden draw | 0.7 s | 0.3% | 0.9 ms |

**By layer, with `cProfile`** (the same game, 1 round, 391.8 s; without it, 153.7 s). The profiler multiplies the time by 2.55 and weighs more on code of many small calls, so the table serves to see the order of magnitude of each layer, not to add up with the one above. Own time, without the children:

| Layer | Share |
|---|---|
| Rules engine (domain models 18.8%, steps 11.0%, rules and rehearsal 9.5%, filters 6.4%, validation 4.4%) | 50.3% |
| Python built-in functions called by all the layers (`isinstance`, `dict.get`, `hash`...) | 23.8% |
| Deep copy of the state | 7.1% |
| Pydantic (creating and validating objects) | 6.4% |
| Translation (view and graph 2.3%, numbers 2.8%, batch 0.9%) | 6.0% |
| Rule of thumb, only its own code | 3.4% |
| Network (model code and PyTorch; the arithmetic itself falls under the "built-in functions", and the call's cumulative is 3.4%) | 1.9% |
| Search, only its own code | 1.0% |
| Recording | 0.05% |

**Counts per simulation** (from the profile): 41 copies of the state (31 from the engine menu's rehearsal, ~8 from the rule of thumb's rehearsals, 2 from the search), 100 engine advances, 1 network evaluation.

**Other measurements:**
- State copy: 0.95 ms in Python (3v3 rule-of-thumb game). In Rust, in version 1: **894 ns and ~32 allocations** (1v1 Arien × Brogan, average of 368 resume points, empty stack); in version 2, after the `performance-1` pass: **0.31 µs and 4 blocks** (another measurement, the benchmark's `--diag`).
- One rehearsed upgrade option: 0.30 s, 35 copies, 79 advances and 642 engine steps. In a 3v3 game of rule of thumb only (29.9 s with the counters on), the 94 rehearsals add up to ~28 s.
- The network alone (h3-b, batch of 1, 1 thread), measured outside the generation: 26 to 31 ms per evaluation (inside the generation, 24 ms on average). Of those, 28 ms are from the 2 message layers and 16.5 ms just from the board's 3,242 fixed neighborhood links. A batch of 64 on the CPU gives 31 to 36 ms per position: batching does not help without a graphics card.
- Memory: each generation worker process takes **735 to 742 MB** (15 processes, 4 h of running; the number includes pages shared between them, so the sum overstates). Each search process of the test server, 400 to 580 MB.

### 1.3 Three findings

**The lock with 9 simulations.** `choose_root_action` only accepts swapping the rule of thumb's favorite when the two compared options have 8 visits or more each (`_EVIDENCE_MIN_VISITS`, `engine.py:385`). That asks for 16 simulations at least, and the generation uses 9. By the code, the played move is always the favorite; when two or more options tie on the rule of thumb's score, the search chooses among them (more visits, then better score). Measured in the 2 rounds: of the 91 decisions with a choice, **in 91 the move stayed among the favorites, 53 had a unique favorite (the search changed nothing) and 38 had a tie (the search broke the tie)**; another 37 roots had a single option. The recorded move target is the played move and the value target is the game's winner, so in the 53 decisions nothing that the simulations computed is used. That is 58% of the simulations and about half the game's time. The sample is one game; the rule comes from the code and holds for all of them.

**The network is 7% today and should become the bottleneck in Rust.** In Python the engine and the rule of thumb dominate. They are exactly the pieces that Rust speeds up the most. The network's arithmetic does not shrink by itself: it is ~150 million multiplications per evaluation (**estimate**, from the model's widths), 85% of them in the board's fixed links. That is why the network slice starts together with the others and measures early (section 4).

**Memory.** In Python, a single search process takes 400 to 580 MB and the live bot uses 14 per decision; on the 1 GB Pi that does not run. In Rust the search is threads that share the fixed data, and section 4.4 gives the budget.

## 2. What to port and what stays in Python

| Piece | Python today | Destination | Reason |
|---|---|---|---|
| Game loop and driving | `harness/game_runner.py`, `runtime/driver.py` | **Rust** | runs at each move; the id fix-up and the "undo" copy go away |
| Rule of thumb | `agents/heuristic_agent.py` (2,275 lines) | **Rust** | plays for everyone inside the simulations: 32% of the time |
| Rule of thumb's rehearsals | `_play_out`, `_rehearse_defense`, `_skill_changes_nothing`, `_pick_closes_the_text`, `_upgrade_trial` | **Rust** | they are copies of the state plus engine advance, which Rust does cheaply |
| ISMCTS search and the lock | `search/ismcts/engine.py`, `node.py`, `strategy.py`, `search/config.py` | **Rust** | 94% of the time goes through it |
| Hidden draw | `runtime/determinize.py`, `goa2/domain/card_knowledge.py` | **Rust** | once per simulation |
| Stable frontier | `runtime/value_boundary.py`, `harness/value_boundaries.py` | **Rust** | defines where the leaf stops and when a value row comes out |
| Hybrid leaf | `search/learned.py` (`HybridLeaf`) | **Rust** | once per simulation |
| Material score (reference bot) | `search/heuristic.py`, `search/public_consequence.py` | **Rust** | it is the matchups' yardstick and the bot without a network; exact arithmetic, serves to check the search without the network in the middle |
| Translation | `observation/*`, `schema/feature_schema.py` (the `vectorize` part), `batching.py` (table format) | **Rust** | 10% today; runs in the leaf and in every recorded row |
| Translation tables | `schema/feature_schema.py`, `schema/vocabulary_v3.py` | **Python is the source; Rust reads the JSONs** | each model's `decision_schema.json` and `stable_value_schema.json` already carry columns, vocabularies and the text hash recipe |
| Network arithmetic (inference) | `gen1_model.py`, `model.py`, `gen1_runtime.py` | **Rust** | once per simulation; see section 4 |
| Network definition and training | `gen1_model.py`, `scripts/train_gen1_npz.py`, `training/native_losses.py`, `native_trainer.py` | **Python** | training stays in PyTorch (map); the architecture is born there |
| Game recording | `training/native_npz.py` (writing) | **Rust** | the generation runs entirely in Rust |
| Reading games in training | `training/native_npz.py` (reading) | **Python** | does not change |
| Generator (processes, resume, a bad game does not bring it down) | `scripts/gen1_selfplay_npz.py` | **Rust** | becomes threads in the same process |
| Matchups (arena) | `scripts/gen1_arena.py`, `evaluation/arena*.py` | **Rust, after the generation** | uses the same pieces; the result's statistical arithmetic can stay in Python reading the result |
| Live server bot (deadline, several processes) | `goa2/server/bot_factory.py`, `search/ismcts/root_parallel.py` | **Rust, with the server** | becomes threads; the ~90 ms `pickle` goes away |
| Network-guided search, draw by visits | `LearnedSearchPolicy`, `PriorSamplingContinuationPolicy`, `VisitSamplingStrategy` | **do not port now** | outside production since 07/12 (lost to the rule of thumb); comes in when a network asks for it |
| Step 3 teacher | `training/move_value_teacher.py` | **do not port now** | only comes in if step 2 shows it is needed (decision of 04/12) |
| Old JSON pipeline, compact value | `training/generation.py`, `dataset.py`, `indexed_dataset.py`, `native_recorder.py`, receipts, `search/compact_value.py` | **do not port** | current training does not use it (checked in `train_gen1_npz.py`) |
| Status page, analysis scripts | `runs/scripts/*` | **Python** | they read files; what each one requires of `meta.json` is **not confirmed** |
| Parity-check recorders | new, in `tools/conferencia/` | **Python** | they run the reference Python, which is the judge |

**What changed in the reference since version 1 (`dc95744` to `bd1adbe`).** One code commit, `6f73357` (07/12, a finding of the Rust engine session): **the search does not simulate the root that the rule of thumb already decided.** With fewer than 16 simulations (`2 × EVIDENCE_MIN_VISITS`) the lock never undoes the favorite, so, when the rule of thumb has a single favorite, `search(skip_settled_root=True)` returns that favorite without running any simulation (`effective_iterations=0`, root with 0 visits, `search/ismcts/engine.py`) and `ISMCTSStrategy(skip_settled_roots=True)` (`strategy.py`) skips `choose_root_action` in that case and **refuses to turn the option on** with `evidence_z=None` or with 16 simulations or more (`ValueError`). The hybrid generator turns the option on and builds the played move's move target without the visits (`native_generation.py`, `_PlayedRootRecorder`). Measured by them in two 3v3 games: 171 of 307 decisions decided, 0 different moves, search time from 1,156 s to 519 s. **For Rust:** the decided root is not simulated (there is no hidden draw or leaf there), so the search loop starts after computing the rule of thumb's scores and looking at how many favorites there are; B8 reproduces the rule and the refusal. The other two commits (`f6e69c6`, `bd1adbe`) only touch `docs/`; the rules (`src/goa2`) did not change. B0 records the search at this commit, with the decided roots included (zero visits).

In the code, the bot is the `bot/` crate (package `goa2-bot`), a workspace member like `server/`, and **only depends on the engine** (`goa2`, plus `serde_json` for the move list; `cargo tree -p goa2-bot` brings no tokio, axum or hyper). It was B2's decision (09/12): separating it from the engine crate leaves the engine with nothing of the bot and forces the bot to use only what the engine leaves public, which is what M4 asks for; the release profile already uses `lto = "fat"`, which inlines across the crate.

## 3. How to check each piece against Python

The style is that of the rules parity check: Python records, Rust redoes and compares, decision by decision.

**The material already exists in the production format, and since B0 (09/12) it is versioned.** Since 04/12 each generated game keeps the seed, the move list (`moves` in `meta.json`) and the tensors of each row. The production generator accepts every hero and the 1v1, 2v2 and 3v3 tables (version 1 only had Arien × Brogan, the two that Rust had). B0 recorded, with `bd1adbe`, 10 rule-of-thumb games, 5 of the search with the network and 5 of the search with the material score, the 32 heroes, 1v1 to 3v3, in `tests/fixtures/bot/` (section 3.7). The 2v2 and 3v3 games already recorded in `runs/` (h3, d2b) continue to serve only for the translation, and only those made with the same rules and the same rule of thumb as the checked commit.

| Piece | Equality required | What Python records | What Rust does |
|---|---|---|---|
| Order of the offers | identical | the raw order of each request's options | compares without sorting |
| Rule of thumb | identical scores and moves | per decision: the score of each option, the move, how many draws were spent | recomputes the scores; then plays the whole game by itself |
| Translation | identical tensors, bit by bit | the game's `.npz` rows | redoes the moves, translates each row and compares |
| Network | score equal up to 1e-5 | PyTorch's inputs and outputs | runs the arithmetic on the same inputs |
| Search | identical visits, sums and move | per decision: suggestions, visits, sum and sum of squares of each option, move; the leaf scores, in order | searches with the same seed, with a material leaf and with a "recorded leaf" |
| Whole generation | statistics, plus the gate that already exists | — | the same measures on both sides |

### 3.1 First of all: the order of the offers

Today's rules parity check sorts the options before comparing (`tools/conferencia/trace_games.py:228`, `tests/trace.rs:177`), so that Python's internal order does not count. The bot depends on the order: the rule of thumb breaks ties by the list order in almost every request type (`heuristic_agent.py:854`), the translation hands over the candidates in the engine's order (`decision_encoder.py:294`) and the lock breaks ties by the caller's order. So the Rust engine has to offer the options **in the same order** as Python, and the rules parity check starts comparing the raw order.

Two data points for ticket 12 (order of sets): the same 3-round 2v2 rule-of-thumb game gave identical moves and tensors with `PYTHONHASHSEED=0` and `=12345`; and the production generation runs **without** setting the variable (read from `/proc/<pid>/environ`). In the bot's part I found no set order leaking into the result. It is one game; the engine was not audited for this.

### 3.2 Rule of thumb: same scores and same moves

It is deterministic: given the state, the request and the draw generator, the answer is a single one. Its draws (`heuristic_agent.py:148`): one number per card in the hand in every card choice, a tiebreak in unit, number and color choice, "1 in 4" in the "choose one" modes, and the upgrade's card. The generator lives the whole game, so repeating the moves requires Python's generator (Mersenne Twister, which `src/py.rs` already imitates for game creation) and **the same order of draws, including those that decide nothing**.

Two test modes, as in the resume points:
1. **Guided:** Rust follows the recorded moves and, at each decision, compares the score it gave each option with the recorded score. An error shows up at the decision where it is born, with the card and the hero.
2. **Loose:** Rust plays the whole game by itself from the seed, and the move list has to come out equal to Python's. It also proves the order of the draws.

The scores are sums of small constants in 64-bit `float`; done in the same order, they come out equal bit by bit. The recorder checks internal pieces separately: a card open or closed (`_text_open`), the defense rehearsal's result, the upgrade rehearsal's scores (those already go in the move, 5th item).

Care in recording: the rule of thumb keeps, per effect id and for the whole process, three answers about the card's recipe (`_TARGET_RULE_EFFECTS`, `_COPY_EFFECTS`, `_PLAIN_TEXT_EFFECTS`, `heuristic_agent.py:1475`). If some effect's recipe varies with the state, the result depends on the process's earlier games. Whether any effect varies is **not confirmed**. The recorder clears those three at the start of each game (`--sem-limpar` does not clear), and **B0 measured the difference: the 10 games (32 heroes) came out byte-for-byte equal with and without the clearing** (only the header's `limpa_caches` field changes). Production does not clear and runs several games per process, so Rust, which creates each game's agent from scratch, reproduces the same result; if one day a new hero varies, the difference shows up in that pair of recordings.

### 3.3 Translation: same tensors, bit by bit

It is possible, and it is what I propose to require. The translation does not use Python's `hash()` or set order, the vocabulary is a frozen list and there is no normalization: every number goes straight through. The floating-point arithmetic is four operations (average level and coins of the team, advantage in the battle zone, progress on the lane and the norm of the text hash), done in 64 bits and converted to 32; division and square root give the same result on both sides. The text hash is blake2b with the recipe written in the model's schema.

The test redoes the game by the move list, translates each root and each frontier and compares with the recorded row, array by array. What should most likely give a difference is not the translation itself, but what comes before it: the per-player view (`goa2/domain/views.py:25`, 694 lines, the same as the frontend's), the topology and the request's numbers. A difference there is an engine difference, and the test message points at the field.

**Direct reading of the value (B9, 09/12).** The player's view in JSON was half the time and almost all the allocation of the translation. For the leaf, which translates one position per leaf, `tensor/direct.rs` reads the same graph straight from the `State` (the JSON view stays as a reference and as the policy's path); the check requires that the two readings give the same position at every frontier of the recorded games, besides tensors equal to Python's (section 3.7).

Pieces with their own test, without the engine: the text hash for all the action ids; the vocabulary indexes read from the JSON; the ordering of pieces and links (text order by bytes); the numbering of the turned cards.

**Done in B4 (09/12).** `bot/src/tensor/` (3,700 lines, no new library): `schema.rs` reads the model's two schemas (`decision_schema.json` and `stable_value_schema.json`, copied to `tests/fixtures/rede/`; the digests match `manifest.json` and the network's, and the 34 heroes have an index in the vocabulary), `blake2b.rs` and `hash.rs` (the text hash by hand, with a vector cache per text and per column, at most 4,096 per column), `canon.rs` (the canonical JSON that numbers the turned cards), `kinds.rs` and `plan.rs` (each piece, link and candidate kind becomes a plan with the schema's columns in order: the code fills typed positions and the schema says where each value falls), `map.rs` (what the map fixes, built once per map: text order of the tiles, zones and lanes, the tile rows and the board links), `translate.rs` (player's view to graph), `decision.rs` (candidates and context of the decision, and the translation of the value frontier), `boundary.rs` (the stable frontier, found with B2's `process_stack_until` hook without pausing the game) and `row.rs` (the tables become the `.npz`'s arrays, in Python's key order). **The player's view is that of `src/domain/view.rs`** (the same as the frontend's): B4 has no visibility rule of its own, it only made 10 of its functions public, for B7 (the hidden draw) to reuse without duplicating. The topology without pieces (`are_connected_neutral`, in `engine/topology.rs`) is that of Python's `automata_topology`: neighborhood and straight line in a state with no occupants or immunity.

**What the check found.** One engine difference, in the first round: Python marks the options of a spell `SELECT_CARD` request with `metadata["revealed_to_chooser"] = True` (`goa2/engine/steps/spells.py`, `_revealed_spell_options`: whoever chooses sees the prepared spells even when they are not theirs) and the translator only accepts a hidden card with that mark; Rust's `spell_request` did not have it. It came in as `OptionInfo::meta` (live game only, like every `OptionInfo`; the frontend's `SELECT_CARD` carries only the ids, so nothing changes for the server). No other difference, in the tensors or in the counts. What looked like a difference in the search games was the test's and not the translation's: the search records every root, the single-option one too, and the rule of thumb only records from 2 candidates.

### 3.4 Network: same score, with a tolerance

Bit by bit is not possible: the order of the sums changes the last bit, and that holds for any way of running the network outside PyTorch. The test runs Rust's arithmetic over the recorded inputs (the `.npz` rows themselves) and requires a difference of up to 1e-5 against PyTorch's output, in both heads. The score enters the search only as an average of simulations; it only changes a move when two options tied on the rule of thumb end up with nearly equal scores.

**Done in B5 (09/12), with an adjustment to the tolerance scale.** `bot/tests/net.rs` runs the 536 rows of `rede.json` (320 move rows with 2,268 candidates and 216 value rows, 1v1, 2v2 and 3v3) over the exported weights. The **absolute** tolerance of 1e-5 does not fit the move scores: they go down to -99, where a `float32` steps by 7.6e-6 at a time, and in the same rows PyTorch itself errs by up to 3.7e-5 against the same arithmetic in `float64` (Rust errs by up to 4.7e-5; average error 4.7e-6 and 6.4e-6). The test then uses the scaled difference, `|a - b| / max(1, |b|)` (absolute up to 1, relative from there on, numpy's `allclose` with `atol = rtol`), with the same limit of 1e-5: **largest difference 8.9e-6 on the move (4.2e-5 in absolute value, over a score of -24.8) and 7.7e-7 on the value**, in both implementations (the portable one and the AVX2 one, which give the same bits). The margin is small but deterministic (the arithmetic only sums in the code's order, with no FMA), and changing the order of the sums requires repeating the check. For the search, 4e-5 on a move score of -25 is irrelevant; the value, which is what the hybrid search uses, stays below 1e-6. The sanity mutation (a weight swapped in a copy of the file, with the CRC redone) makes the test fail on the move, and each network part's whole tensor changed by 0.01 makes the head that uses that part fail.

### 3.5 Search: deterministic, with Python's draw

The search recreates the generator at each decision with the team's seed (`engine.py:2262`) and spends draws on the hidden draw and on the descent of the tree (`node.py:99`). With the same generator, the same order of draws and the rule of thumb already checked, it is repeatable. Three proofs, from the most exact to the widest:

1. **With the material score** (reference bot, no network): visits, sums and move of each decision have to match Python. There is no network to introduce noise. **Done in B8** (09/12): 307 decisions, 0 differences.
2. **With a recorded leaf** (hybrid): Python records the score that the network gave at each leaf, in order; Rust, in check mode, uses those scores in place of its own network. Everything has to match: it is the proof of the hybrid leaf (frontier, copy, rule of thumb up to the frontier) without depending on the network's last bit. **Done early in B8** for the search (the tree, the draw, the lock and the rule of thumb playing for everyone, with the recorded score in place of the leaf: 357 decisions of the 5 games with the network, 0 differences; section 3.7) and **completed in B9** (09/12) with the stable frontier, the copy and the leaf's rule of thumb, which has a separate generator: the same 357 decisions, 1,268 leaves, 0 differences, and the leaf generator's words equal after each of the 1,268.
3. **With Rust's network:** the whole game should come out equal to Python's, barring a tight tie. One counts in how many decisions the move differs and looks at each one: the only acceptable difference is one where the scores of the tied options differ by less than the network's tolerance. **Done in B9** (09/12): in the 357 decisions of the 5 games with the network, **0 different moves**; the 1,268 leaves stay within the network's tolerance (1e-5), the worst at 1.0e-6 from the recorded one; no decision was left to examine (section 3.7).

`sqrt` gives the same result on any machine; `log` (from the exploration formula) comes from the system library, equal for Python and Rust on the same PC and possibly different on the Mac. Proofs 1 and 2 hold on the PC; on the Mac and the Pi, 3 holds.

The server's bot uses a wall-clock deadline and several processes, so it is not repeatable even in Python. Parity check only by a fixed number of simulations.

### 3.6 Whole generation

**Scope change (09/12, Jonathan): Rust is the reference for the bot and generation.** What training and the game require stays; the comparison with Python becomes a record (3.7, "The generator in Rust").

- The gate: the new generator against the plain rule of thumb, at least 30 of 60. **Done (B10).**
- Python training (`train_gen1_npz`) reads what Rust generates and trains on it. **Done (B10).** The format is the interface with training.
- Games per hour on the PC and the Mac, memory and stability in a long run. **Done (B10)** (the Mac: the earlier measurements; it was busy for the long run).
- ~~The same status-page measures on both sides, with the same seeds~~ and ~~games equal to Python's~~: done before the scope change and kept as a record.

### 3.7 B0's material (09/12)

All in `tests/fixtures/bot/`, recorded through the generator's production path (`gen1_selfplay_npz._play`) with the recorders of `tools/conferencia/bot/`, **without editing the reference**: what instruments is swapped in the recorder's process (monkeypatch) and the draws are counted by a subclass of `random.Random`. **Judge:** `bd1adbe`, the reference worktree's HEAD at recording time, written in `ref.commit` of every file (`tests/bot_fixtures.rs` checks that it is a single one). The worktree moved from `f6e69c6` to `bd1adbe` during the work (only `docs/`), so everything was recorded again at `bd1adbe`. CPU only, `PYTHONHASHSEED=0`, Python 3.14.10, torch 2.14.0 (1 thread), numpy 2.5.2. Floating-point numbers go as 16 hexadecimal digits (the bits of the `float64`; 8 for the network's `float32`), because `serde_json` without `float_roundtrip` may err by 1 ULP when reading a decimal.

| File | What it has | Games and rows | What it proves in the design |
|---|---|---|---|
| `sorteios.json` | 10,880 mixed calls of CPython 3.14's `random.Random` (37 seeds: integers from 0 to over 256 bits, negative, the production 256-bit seeds, text and bytes) with the position in 32-bit words | 37 seeds | B1; `src/py.rs` |
| `regra-de-bolso.jsonl.gz` | per decision: the request (`to_dict()`) and the options **in raw order**, each option's score where the rule of thumb gives a score (`null` where not), the answer, the words that the agent's draw spent (before and after), the state's CRC, and the internal answers of `_text_open` and of the defense rehearsal; per game: seeds and words of each agent | 16 games (8 of 1v1, 5 of 2v2, 3 of 3v3; 4 to the end), 3,957 decisions (821 of planning and 3,136 of request), the engine's 13 request types and planning (`CONFIRM_PASSIVE` only opens at level 8: it comes from two whole 1v1s found by sweep, see "B3's proofs") | 3.1 and 3.2 |
| `busca-rede.jsonl.gz` | per search decision: the options in the engine's order, the rule of thumb's suggestion (prior) for each one, visits, sum and sum of squares of the child of each option and of the root, the most robust child, the move after the lock, the cause of the search not even running (`singleton` or `settled`), and per simulation the words of the search's draw, the option descended, the value and the leaf scores in the order requested (with the words that the rule of thumb spent up to the frontier); 256-bit `seeds` of each side | 5 games, 371 decisions (357 of search; 1,268 simulations and leaf scores) | 3.5, proofs 2 and 3 (Python's network in the middle; it also serves as a "recorded leaf") |
| `busca-material.jsonl.gz` | the same, with the material score (`HeuristicLeafEvaluator`, `tanh(material/5)`) in place of the network | 5 games, 317 decisions (307 of search; 1,828 simulations) | 3.5, proof 1 |
| `oculto-jogos.jsonl.gz` | per `determinize` call: the perspective's hero, the generator's seed, the words spent before and after, and what the draw left in each other hero (hand, discard, played slots, turn card, second card, state of each deck card, confirmation lists), the path of the hypotheses that each hero took and, in the special calls, `force` (forced fallback path) or `prep` (a two-card hero who already said "I'm done") | 25 games (the 16 of the rule of thumb, all the planning decisions; the 9 of the random bot to the end, one in six), 4,879 calls | 3.5, B7 |
| `oculto-busca.jsonl.gz` | the same, of each call that the real search makes (`engine._simulate`), on the 256-bit seed and at the position where the search was; outside planning only the position | the 5 games of the search with the material score, 1,828 calls (672 in planning) | 3.5, B7 |
| `rede.json` | PyTorch's output (CPU, float32) in both heads: the score of each candidate (the mask of the valid ones) and the value of a sample of rows of the kept `.npz`; tolerance 1e-5 | 536 rows of 9 games (320 move, 216 value) | 3.4 |
| `traducao.json.gz` | what production Python computes without a game, for B4: BLAKE2b (16 vectors), text hash of 369 texts, canonical JSON, 175 vocabulary indexes, the numbering of the turned cards (from `_GraphBuilder._cards`) and the order of tiles, zones and lanes of each built-in map | 369 texts, 12 cases, 175 indexes, 2 card scenarios, 6 maps | 3.3 and 3.7 |
| `train/<game>/meta.json`, `*.npz` | what the generator writes: `meta.json` (moves, winner, seeds, counts) always; the `.npz`s (the move and value rows) in the games marked in the recorder | 26 folders, 46 `.npz` in 9 of them | 3.3 and B6 |

**Tables.** 1v1, 2v2 and 3v3, the 32 heroes (the 8 requested are there: Razzle, Min, NebKher, Gydion, Emmitt, Tali, Dodger and Mortimer), on `forgotten_island` (the only map that the production generator plays: `gen1_selfplay_npz.py:113`) and one rule-of-thumb game on `magma_and_ice`, which the live server's bot also plays. Type `LONG`. The games are cut at 3 rounds (`max_rounds=3`; the production generator would discard a cut game, the recorder publishes it with `winner: null` and `partial: true`) to fit in git; **two** rule-of-thumb games go to the end (1v1 Arien × Brogan and 2v2 Min, Emmitt, Dodger and Mortimer), with a winner and an end of game. The search ones have 2 to 3 rounds and 9 simulations (the production value), plus one of 16 and (only with material) one of 32, in which the lock (8 visits per option) and the refusal of `skip_settled_roots` (16 simulations or more) act.

**What the search does not even run.** In the 4 games of 9 simulations with the network, **of 326 search decisions, 226 (69%) came out without a simulation**: 96 with a single option (`singleton`) and 130 with a unique rule-of-thumb favorite (`settled`, `6f73357`); in the 16-simulation one, 8 of 31 (only the single-option ones, because the option is turned off). B8 reproduces both causes.

**Reproducible.** Independent recordings gave the same content, byte by byte after decompressing (rule of thumb 4, search with the network 3, with material 2, in the order in which B0 made them; the re-recording by `regravar_bot.sh` is the last of each) (gzip carries the file name in the header; the `.npz`s are repacked with a fixed date and `compresslevel=9`). With `PYTHONHASHSEED=12345` (`BOT_B0_HASHSEED_LIVRE=1`) it came out equal in the rule of thumb (10 games) and in the search with the network (2 games): **the recording does not depend on the text hash**, which confirms ticket 12's data in section 3.1. The search and rule-of-thumb agents do not use `numpy` or `torch` to decide: every decision draw comes from `random.Random` (the search recreates its own at each decision with the 256-bit seed; the rule of thumb's last the game); `torch` only enters the network's arithmetic. **Clearing the three rule-of-thumb caches** (`_TARGET_RULE_EFFECTS`, `_COPY_EFFECTS`, `_PLAIN_TEXT_EFFECTS`) at each game **changed nothing** in the 10 cut games (`--sem-limpar` gives the same file, only the header's `limpa_caches` field differs).

**The recorder does not change the game.** The benchmark below plays the same games again, with no hook at all, and the move list comes out equal to the recorded one in all of them.

**Python's benchmark** (one game at a time on one core, `taskset -c <n>`, `nice -n 19`, with no hook at all, through the production path; "decisions" are the applied ones, the `moves` of `meta.json`; the machine had the production generation on cpus 0-3 and 8-11 and an average load near 18: **order of magnitude**, not a value to check against). `tools/conferencia/bot/regua.py`:

| Game type | Table | Game | Decisions | Seconds | ms per decision | Moves equal to the recorded |
|---|---|---|---|---|---|---|
| rule of thumb, `--heuristic` | 1v1 | arien-brogan | 101 | 11.6 | 115 | yes |
| rule of thumb, `--heuristic` | 1v1 | arien-brogan-completa | 307 | 21.3 | 69 | yes |
| rule of thumb, `--heuristic` | 1v1 | gydion-tali | 115 | 13.0 | 113 | yes |
| rule of thumb, `--heuristic` | 1v1 | razzle-nebkher | 135 | 15.5 | 115 | yes |
| rule of thumb, `--heuristic` | 2v2 | cutter-swift-silverarrow-ignatia | 217 | 30.5 | 141 | yes |
| rule of thumb, `--heuristic` | 2v2 | magma-wasp-sabina-garrus-whisper | 211 | 40.1 | 190 | yes |
| rule of thumb, `--heuristic` | 2v2 | min-emmitt-dodger-mortimer | 235 | 40.5 | 172 | yes |
| rule of thumb, `--heuristic` | 2v2 | min-emmitt-dodger-mortimer-completa | 465 | 57.9 | 124 | yes |
| rule of thumb, `--heuristic` | 2v2 | snorri-hanu-wuk-xargatha | 219 | 24.6 | 113 | yes |
| rule of thumb, `--heuristic` | 3v3 | dodger-mortimer-ursafar-trinkets-misa-bain | 350 | 69.0 | 197 | yes |
| rule of thumb, `--heuristic` | 3v3 | mrak-widget-brynn-rowenna-takahide-tigerclaw | 340 | 75.0 | 221 | yes |
| rule of thumb, `--heuristic` | 3v3 | razzle-min-gydion-nebkher-tali-emmitt | 350 | 77.3 | 221 | yes |
| hybrid with the network, 9 simulations | 1v1 | arien-brogan-n9 | 62 | 35.9 | 578 | yes |
| hybrid with the network, 16 simulations | 1v1 | gydion-tali-n16 | 33 | 132.0 | 4001 | yes |
| hybrid with the network, 9 simulations | 1v1 | razzle-nebkher-n9 | 91 | 73.7 | 810 | yes |
| hybrid with the network, 9 simulations | 2v2 | min-emmitt-dodger-mortimer-n9 | 73 | 177.8 | 2436 | yes |
| hybrid with the network, 9 simulations | 3v3 | razzle-min-gydion-nebkher-tali-emmitt-n9 | 112 | 374.9 | 3347 | yes |
| hybrid with the material score, 9 simulations | 1v1 | arien-brogan-n9 | 68 | 35.5 | 523 | yes |
| hybrid with the material score, 16 simulations | 1v1 | gydion-tali-n16 | 35 | 101.9 | 2912 | yes |
| hybrid with the material score, 32 simulations | 1v1 | razzle-nebkher-n32 | 35 | 207.0 | 5915 | yes |
| hybrid with the material score, 9 simulations | 2v2 | min-emmitt-dodger-mortimer-n9 | 70 | 154.8 | 2212 | yes |
| hybrid with the material score, 9 simulations | 3v3 | razzle-min-gydion-nebkher-tali-emmitt-n9 | 109 | 296.2 | 2717 | yes |

In summary, **ms per applied decision, per table** (the arithmetic adds up all the game's decisions, also those that the search did not even simulate, so it is an average that changes with the fraction decided by the rule of thumb):

| | 1v1 | 2v2 | 3v3 |
|---|---|---|---|
| rule of thumb (`--heuristic`) | 93 ms (4 games) | 144 ms (5) | 213 ms (3) |
| hybrid with the network, 9 simulations | 716 ms (2) | 2,436 ms (1) | 3,347 ms (1) |
| hybrid with the material score, 9 simulations | 523 ms (1) | 2,212 ms (1) | 2,717 ms (1) |
| hybrid with the network, 16 simulations | 4,001 ms (1) | | |
| hybrid with the material score, 16 / 32 simulations | 2,912 / 5,915 ms (1 each) | | |

The material score costs from 81% (3v3) to 91% (2v2) of what the game with the network costs on the same tables (they are different games: the leaf changes the moves), so **in Python the network does not dominate the time**, which matches section 1.2 (network ~7%). The cost per decision grows with the table: 3v3 costs 4 to 5 times 1v1 in both leaves. The two rule-of-thumb games to the end (307 decisions in 21 s at 1v1, 69 ms each; 465 in 58 s at 2v2, 125 ms each) come out cheaper per decision than the ones cut at 3 rounds (115 and 172 ms), and that is why the average above mixes the two game sizes: use the game's column, not just the average.

**The random bot (B2, 09/12).** `tools/conferencia/bot/gravar_aleatorio.py` (in `regravar_bot.sh`) plays through the production path (`run_game`, the `RandomAgent` seeded like the generation's factory, `seed * 16 + index`, and the production move recorder; nothing of the reference is edited) 9 games and writes `aleatorio.jsonl.gz` (header with `bd1adbe`; per game the seeds and the 32-bit words that each generator spent) and the 9 `train/09700NN-<N>v<N>-aleatorio/meta.json`. **To the end:** production's `max_rounds` of 40 cuts almost every random game (they last 23 to 61 rounds), so the recorder uses 200 and the 9 end in `game_over`. 1v1, 2v2 and 3v3 (3 of each), 27 of the 32 heroes, both game types and 3 maps, 19,447 moves (354 rounds), 7 blue wins and 2 red. The `tests/fixtures/bot/` folder went from 10 to 11 MB (cap of 15). Recording again gives the same content (checked after the last change to the recorder).

| Game | Map, type | Rounds | Moves | Winner |
|---|---|---|---|---|
| a-1v1-arien-brogan | forgotten_island, LONG | 52 | 1,449 | blue |
| a-1v1-razzle-gydion | forgotten_island, LONG | 44 | 1,289 | blue |
| a-1v1-emmitt-cutter | vexing_cliffs_v2, QUICK | 42 | 1,340 | blue |
| a-2v2-min-hanu-trinkets-wuk | forgotten_island, LONG | 42 | 2,654 | blue |
| a-2v2-wasp-sabina-garrus-whisper | magma_and_ice, LONG | 61 | 3,492 | red |
| a-2v2-tali-xargatha-snorri-misa | forgotten_island, QUICK | 35 | 2,095 | red |
| a-3v3-razzle-min-gydion-nebkher-tali-emmitt | forgotten_island, LONG | 23 | 2,142 | blue |
| a-3v3-dodger-mortimer-ursafar-trinkets-misa-bain | forgotten_island, QUICK | 26 | 2,392 | blue |
| a-3v3-hanu-cutter-brynn-rowenna-takahide-tigerclaw | forgotten_island, LONG | 29 | 2,594 | blue |

**B2's proofs** (`cargo test --release -p goa2-bot`):
- **The random bot comes out equal** (`tests/random.rs`): Rust creates each game **from the seed alone**, plays with the `RandomBot` and the move list is Python's, move by move, in the 9 games; the winner, the rounds, the turns and **each generator's position** (the 32-bit words spent per hero: 38,146 in total) also come out equal, which proves the order of the draws and not just the result.
- **M1** (`tests/m1.rs`): the 26 games of B0 (16 of the rule of thumb, 5 of the search with the network and 5 with material; there were 22 until B3) redone by the driver following the recorded moves; at each decision (3,957 + 371 + 317) the options in the engine's raw order (the planning hand and the `UPGRADE_PHASE` offer included) are the recorded ones, and the moves, the end and the rounds too. Swapping the first two options of a recorded decision makes the test fail, with the decision and the two lists.
- **M2** (`tests/stop.rs`): at each decision of 19 games (the 16 of the rule of thumb and 3 of the random bot, 10,202 decisions; there were 15 and 9,290 until B3) the move is applied on a copy of the state stopping before **every** step (44,983 steps one by one) and stopping before each `ResolveCombat` and `ConfirmResolution` (4,966 stops, with the step checked at the top and no request open); the whole state, compared by `Debug`, is the driver's at the next decision and at the end of the game. Losing the stopped step (one `pop` too many) makes the test fail at decision 3.

**Random bot benchmark** (one core, cpu 5, `nice 19`, the machine with the production generation on cpus 0-3 and 8-11 and an average load of 13 to 15: **order of magnitude**; the x86_64 PC, the Pi and the Mac are left for B10). Rust: `bot/examples/regua_bot.rs`, 10 s around the 9 games, **creates the game, plays and keeps the moves** (the parity check with Python comes before and outside the timing). Python: `tools/conferencia/bot/regua.py --grupo aleatorio`, 3 passes of the same 9 games through the production path (with the production move recorder, without the draw counter); the moves came out equal to the recorded ones in all 27. Same seeds, same games.

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| games per second | 0.40 | 193 (181 to 195 in 4 measurements) | 480 |
| rounds per second | 15.8 | 7,590 | 480 |
| moves per second | 867 (1.15 ms per move) | 416,500 (2.4 µs per move) | 480 |
| 1v1 (1,359 moves per game) | 1.64 s | 4.56 ms | 360 |
| 2v2 (2,747 moves per game) | 3.05 s | 5.00 ms | 610 |
| 3v3 (2,376 moves per game) | 2.79 s | 5.98 ms | 470 |
| memory peak | not measured | 9.1 MB (`VmHWM`, with the parity check's Python moves in memory); **5.3 MB** just playing (`--sem-conferir`, from 3.6 MB before the first game: the built-in heroes and maps) | |

Creating the game costs 0.49 ms (9% of the time). Keeping the move list costs nothing visible (192.6 without the list, 192.8 with it). The number of moves per game changes with the heroes (the 2v2s last more rounds), so the comparison per table holds by each game's "Rust ÷ Python" column, not by the average across tables. **What the benchmark says:** the generation of random games stops weighing (a game in 5 ms against 2 s); the cost of production comes from the rule of thumb and the search (sections 1.2 and 8), which are B3 and B8.

**The rule of thumb's planning in Rust (B3a, 09/12).** `bot/src/thumb.rs` (`Thumb`: `choose_planning`, `score_card`, `card_actions`; one `PyRandom` generator per hero with the production seed, `seed * 16 + index`), `text.rs` (the reading of the cards' text: `_text_open` and what it calls), `dodge.rs` and `knowledge.rs` (the dodge risk and the public knowledge of the enemy deck). Python's three per-effect tables, which grow without a cap, become three vectors with one entry per card in the game; the recognition of text by class and by phrase became the step's type and the context's key. **Proofs** (`cargo test --release -p goa2-bot --test guided`, the guided mode of section 3.2):

- **Rule of thumb, 629 planning decisions in the 12 games of B3a (821 in today's 16, 2,797 scores, all equal):** the 2,141 card scores match Python's in the 64 bits of the `f64`; the chosen card is the same in all 629; the hero's generator ends each decision at the same position (the 32-bit words: one `random()` per card in the hand, even when the score already decided); and the answers of `_text_open` (those from inside another included, in the order in which Python gave them) are the recorded ones. In B3a the test took the generator to the recorded position before each decision (`Thumb::advance_to`); in B3 the answers to requests draw and the test only checks the position.
- **The live server's agent** (`exact_cards=True`, `server/bot_factory.py:95`: asks the engine's action menu what each card offers; the production generator does not use it, which is why B0 did not record it): the recorder gained a shadow agent that scores the same hand over the same state (`scores_exatas`; in 56 of the 629 decisions the scores differ from the quick ones) and Rust matches all 2,141. The re-recorded file only gained `scores_exatas` and `sondas`: the rest, the `meta.json`s and the `.npz`s, came out equal to the versioned ones.
- **The hero queries of the text** (Ursafar's `_enraged`, Snorri's `_rune_active`) recorded at every decision of those two heroes (`sondas`), not just where the text reading reaches them: 53 queries, all equal, 39 true and 14 false.
- **Search with the material score (5 games):** the search's prior is the softmax of the scores (`_normalize_weights`): 72 planning decisions, 244 priors, equal in the 64 bits. The sum is that of CPython 3.12 onward's `sum()`, **compensated** (Neumaier, `py::float_sum`): the naive left-to-right sum erred the last bit of 42 of the 244. **With the network (5 games):** the prior is the network's, with no rule-of-thumb score to check; Rust only scores the 80 hands (278 cards) and each score has to be a number.
- **The test sees:** swapping the `nextafter` tiebreak for the raw score brings down 975 of the 2,141 scores, 91 of the 629 choices and 185 of the 244 priors.
- **Coverage of each hero's paths** (counted by `Thumb` itself, `track_coverage`). The fixed lists by id (`_LIVE_OPENING_CARD_IDS`, 4 cards; `_PIECE_CARDS`, 4; `_ENEMY_CONDITION_SKILLS`, 22) appear in the games in 4, 4 and 9 cards, and the whole lists are checked separately by unit tests against the transcription of Python's list (each id of the list is a card of the data). What the games exercise: 66 spell schools, 22 skills that change nothing (`_skill_changes_nothing`), 4 Reload!s, 13 attacks of a piece that is not the hero (Razzle), 148 targets with a computed dodge risk (88 with a risk) and 27 with no deck that the public sustains (Min, Dodger and Snorri). The two hero queries only showed up on one side in the text reading (Ursafar never enraged, Snorri always with the rune lit): the `sondas` cover both sides, which is why it was not necessary to record one more game.

**Planning benchmark** (one core for each side, `nice 19`, the machine with the production generation on cpus 0-3 and 8-11 and an average load near 18: **order of magnitude**; the x86_64 PC, the Pi and the Mac are left for B10). The same 629 decisions of the 12 games. Rust: `cargo test --release -p goa2-bot --test guided planning_ruler -- --ignored --nocapture` (cpu 4, 7 passes; times only `plan_scored`, the engine between the decisions stays out, without the trace or the coverage). Python: `tools/conferencia/bot/regua.py --grupo planejamento --passadas 3` (cpu 6; plays the 12 games through the production path and times only `choose_planning` of the game's decisions: the plannings that the upgrade rehearsal plays on a copy, ~18 per decision, stay separate; the per-effect caches are emptied at each game, as `Thumb` starts each game with empty tables).

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| planning decisions per second | 265.5 (passes: 311.5; 265.5; 179.1) | 75,441 (worst 47,946, best 77,100) | 284× (median; 242× against Python's best pass) |
| microseconds per decision | 3,766 | 13.3 | |

**What the benchmark says:** the planning stops weighing; the arithmetic that dominated the rule of thumb's time in Python (each card reads the text, asks range and computes the dodge risk) costs 13 µs per decision in Rust. The cost of the whole rule of thumb now comes from the answers to requests and the rehearsals (B3's part 2). **The engine did not get worse:** the engine's usual benchmark (`examples/regua.rs`, cpu 5, 3 alternations of 8 s between the `origin/main` binary and B3a's) gave medians of 880,291 against 873,623 decisions/s; in `--mesa`, 526,025 against 526,238 (the recording of revealed cards and the request-numbers key stay off in the engine; `Game::tracks_reveals` only turns on in `goa2_bot::create`).

**The whole rule of thumb in Rust (B3, 09/12).** `bot/src/answer.rs` (`Thumb::choose_input`, `score_option` and everything they call, for the engine's 13 request types, plus the upgrade) and `bot/src/rehearse.rs` (the rehearsals: `_option_trials` and `_play_out`, `_piece_choice_score`, `_rehearsed_defense` and `_rehearse_defense`, `_upgrade_trial`), and `Thumb::pick_closes_the_text` in `text.rs`. What Python recognizes by text became a type: the request's phrase became the `ReqKind` plus the step at the top of the stack (`Step::ChooseActingPiece` is "which piece does the action", `Step::MultiSelect` with `Key::ClearTargets` is the token cleanup, `Step::CastSpell` is the spell to cast), the options' metadata keys (`type`, `value`, `defense_value`...) come from `Request::option_info` and `Request::context`. The only dictionary without a cap that remained in the file, `_BATTLE_DISTANCE_CACHE` (by map name and set of battle zones), became `ZoneTable`: the zone-to-zone distance, `zones × zones` bytes, computed once per game; the battle zone is read from `State::battle_zones` on the spot (the table does not depend on it). **The rehearsals run on a copy of the state:** `State::clone`, `submit_input`, `process_stack_until` stopping at `FinalizeHeroTurn` (the action) or at `ResolveCombat` (the defense); the `UNIT_DEFEATED`s come out of the events as data (`Events::on()` only on the copy) and `Key::BlockSucceeded` is read after resolving only the combat step. The live state arrives by reference, so no rehearsal writes to it. The agent inside a rehearsal is the same `Thumb` with the configuration swapped and a copy of the freshly seeded generator (Python's `HeuristicAgent(seed=0)`); `Thumb::depth` says it is a rehearsal, and then the text-reading trace, the defense one and the coverage do not count (the recorded `internos` is only the outside agent's). The upgrade rehearsal plays the next 2 rounds with a separate `Thumb` (seed 0, the per-card tables swapped with the outside one's) through the driver's same `play`.

**B3's proofs** (`cargo test --release -p goa2-bot --test guided --test free`):
- **Guided, at each request decision** (`the_rule_of_thumb_answers_match_the_recorded_ones`; 16 games, 3,136 request decisions and 821 planning ones): the **19,100 option scores** are Python's in the 64 bits of the `f64` (where Python computed no score, Rust did not either: the stored score is the first of each option), the 3,136 answers are the recorded ones, the hero's generator is at the same position before each decision (3,957, planning included) and after (3,136, the draw that decides nothing also counts) and the internal answers (`internos`: the text readings and the **23 defense rehearsals**, 15 of them blocking) are the same; in the upgrade, the rehearsal scores of each offered card also (148 decisions). Nothing takes the generator to the recorded position (`Thumb::advance_to` left): a draw out of order shows up at the decision where it is born. The requests, by type: `CHOOSE_ACTION` 1,505, `SELECT_HEX` 567, `SELECT_UNIT` 372, `SELECT_NUMBER` 155, `UPGRADE_PHASE` 148, `SELECT_CARD_OR_PASS` 106, `SELECT_UNIT_OR_TOKEN` 98, `SELECT_CARD` 57, `CHOOSE_RESPAWN` 32, `CHOOSE_RESPAWN_HEX` 32, `SELECT_OPTION` 29, `CHOOSE_ACTOR` 27 and `CONFIRM_PASSIVE` 8.
- **Loose** (`bot/tests/free.rs`, B3's done criterion): Rust plays the 16 games from the seed alone, with `Thumb::new(&game, seed, Config::production())` and the `play` driver, and the move list (with the rehearsal scores attached to each upgrade's move, as Python's generator attaches them) is the recorded one, move by move to the end: **3,957 moves**, 4 games to victory (same winner and same rounds), 12 cut at 3 rounds, and each hero spent the same words of the generator.
- **Coverage.** None of B0's 12 games carried `CONFIRM_PASSIVE`: the optional passive is the supreme card's, which only opens at level 8, and the games cut at 3 rounds do not get there. A sweep of Rust games (the rule of thumb against itself, 1v1 with the optional-passive heroes, 60 seeds; the program stayed out of git) showed that 24 of 60 games reach level 8 and ask for the confirmation. Two of them, the shortest games, were recorded by Python to the end: `h-1v1-silverarrow-arien-completa` (281 decisions, 1 request) and `h-1v1-swift-silverarrow-completa` (367 decisions, 7 requests). Python played both **with the same number of moves that Rust's sweep had predicted** (281 and 367) and the 8 decisions come out equal. Two other sweeps (500 seeds of 1v1 and of 2v2 at 3 rounds, the 32 heroes) found what the 12 games did not exercise in `choose_input`: the token cleanup (`h-1v1-mortimer-swift`, 3 requests) and the token that closes the card's text (`h-1v1-rowenna-nebkher`, 2); recorded too, at 3 rounds. The test fails if one of the 13 request types or one of those paths leaves the fixture. What the 16 games exercise in `answer.rs`, counted by `Thumb::coverage` (`answer:...`): option rehearsals (`SELECT_NUMBER` 69, `SELECT_CARD` 4, `SELECT_UNIT` 3) and piece rehearsals (2), random exploration (26), color choice (30), only allies on the table (95), card back from the discard (10), movement that the enemy offers (14), rehearsed defense (23), live opening skill (7), no target in range (11). **With no recorded game:** the drawn upgrade without a rehearsal (`try_upgrades` off, or a single card), which the production generator does not use.
- **Fixture.** `regra-de-bolso.jsonl.gz` went from 12 to 16 games (from 3,045 to 3,957 decisions; the first 12 come out **equal** to the versioned one, checked line by line after decompressing, and the 12 `meta.json`s too) and the `tests/fixtures/bot/` folder came to 11.2 MB (cap of 15). M1 now redoes the 26 games of B0 (4,645 decisions) and M2 the 19 (16 of the rule of thumb and 3 of the random bot: 10,202 decisions, 44,983 steps one by one and 4,966 stops at the combat), all equal.

**Whole rule-of-thumb benchmark** (the 16 games, one core for each side, `nice 19`, the machine loaded by other sessions: **order of magnitude**; the x86_64 PC, the Pi and the Mac are left for B10). Rust: `bot/examples/regua_bot.rs --regra` (cpu 5; checks the moves outside the timing; creates the game, plays with `Thumb::new(.., Config::production())` and keeps the move list, 3 measurements of 15 s). Python: `tools/conferencia/bot/regua.py --grupo regra` (cpu 6, one pass, production path with no hook at all; the moves came out equal to the recorded ones in all 16):

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| games per second (all 16) | 0.0329 (487 s for the 16) | 23.3 (23.1; 23.3; 23.5) | **709×** |
| moves per second | 8.1 | 5,763 | 709× |
| 1v1 (8 games, 4 to the end), per game | 17.4 s | 13.0 ms | ~1,340× |
| 2v2 (5), per game | 31.3 s | 62.7 ms | ~500× |
| 3v3 (3), per game | 63.7 s | 105.2 ms | ~600× |
| memory peak | 902 MB (the whole process, with `torch` imported, `/usr/bin/time -v`) | **13.3 MB** (`VmHWM`; 11.8 MB before the first game: heroes, maps and the games table) | |

The ratio per table holds by column, not by the average across tables (each one mixes cut and whole games). **Memory:** the peak is the same with 80 games (3 s) and with 1,024 (45 s), 13.3 MB: nothing grows with the number of games (what `Thumb` keeps lives and dies with the game: three vectors of one entry per card, the map's `ZoneTable`, one generator per hero; the traces and the coverage only exist when on). **What the benchmark says:** the rule of thumb stops being Python's bottleneck (from 32% of the generation's time, section 1.2); playing the rule of thumb alone, a whole 1v1 game costs 13 ms. The engine (`src/`) and the server did not change in this step, so the engine's benchmark was not repeated.

**The hidden draw in Rust (B7, 09/12).** `bot/src/determinize.rs` (`goa2_bot::determinize(&game, &st, perspective, &mut rng) -> Result<State, Error>`) redoes `automata/runtime/determinize.py` with the hypotheses of `knowledge::hypotheses` (the same as `card_knowledge`'s, now ordered like Python's `sorted` and with the `Items` ladder of items: exact, with effect leftover, ignored). Outside planning it is just the copy, without spending a word. In planning, for each other hero in the table's order: puts the committed cards back in the hand (`uncommit_card`), draws the deck among the hypotheses (`choice` = `randbelow`; the off-pattern heroes, Min, Dodger and Snorri, only by level), redoes the common cards (`_apply_loadout_hypothesis`) and draws again each committed card of the new hand (`commit_card`); the perspective's slot leaves the list while the others recommit and returns at the **end** (the order of Python's dictionary changes). **The true state never changes** (`st` is `&State`) and the copy is the only allocation.

**B7's proofs** (`cargo test --release -p goa2-bot --test hidden --test gate`; recorder `tools/conferencia/bot/gravar_oculto.py`, nothing edited in the reference):
- **Equal to Python, call by call** (`the_draws_equal_the_python_ones_in_the_games` and `..._in_the_search`): the recorder plays B0's games again through the production path and, at each `determinize` call, records the hero, the generator's seed, its position before and after (32-bit words) and what the draw left in each other hero. Rust redoes the game by the moves, repeats the call on the decision's state with the generator at the same position and has to draw the same and stop at the same word. **6,707 calls, no difference:** 4,879 in 25 games (the 16 of the rule of thumb, 1v1, 2v2 and 3v3 with the 32 heroes, in all the planning decisions; the 9 of the random bot to the end, with high levels) and 1,828 in the 5 games of the search with the material score (1v1 with Razzle, 2v2 with Min, Emmitt, Dodger and Mortimer, 3v3 with six of the eight requested), of which 672 in planning (the generator's position also checked in the others, where it only clones). In the 4,879 the recorder **forces** the two fallback paths of the hypotheses (Python only falls into them if the public items do not match; 1,402 calls with `force`: items with leftover and only the revealed cards) and makes 27 calls of a two-card hero who already committed the first and said "I'm done" while another plans (`planning_done`). Coverage: 972 calls with the perspective already committed, 103 with the second card (Emmitt) hidden, 154 with a hero who passed; per drawn hero, path E (exact items) 14,004 times, A (items with leftover) 3,846, F (only the revealed) 1,923 and N (Min, Dodger, Snorri: level only) 2,089.
- **What the draw must not touch.** At each call the test checks that the true state stayed equal (`Debug`), that the perspective's hero did not change and that, with the fields that the draw redoes put back to what they were (hand, discard, played slots, turn card and second one, the deck's cards, the confirmations), the rest of the state is the true one. And the visibility rule: where the draw left the table as it was, the **view that the frontend builds for the perspective** (`view::build`) is the same as in the true state (4,046 of the 4,879 games' calls; in the other 833 Python changes the table, see below; **since B12 it is all 4,879**).
- **Dependency gate** (`bot/tests/gate.rs`): `Cargo.lock` shows that `goa2` and `goa2-bot` do not reach `tokio`, `axum` or `hyper`; the server depends on the bot, never the reverse (`cargo tree -p goa2-bot` gives the same).

**Draw benchmark** (the 821 planning decisions of the 16 rule-of-thumb games, the deciding hero's `determinize`, only it timed; Rust on cpu 5, Python on cpu 6, `nice 19`, the production generation on cpus 0-3 and 8-11: **order of magnitude**):

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| draws per second | 518.1 (passes: 518.1; 471.0) | **64,770** (7 passes: 64,013 to 66,700) | **125×** (137× against Python's worst pass) |
| microseconds per draw | 1,930 | 15.4 | |
| 1v1 / 2v2 / 3v3 (µs per draw) | 2,080 / 1,712 / 1,978 | 16.4 / 16.3 / 11.0 | |
| memory | | `VmRSS` 74,220 kB before and after the 7 passes (5,747 draws), `VmHWM` equal: **nothing grows** (the 74 MB are the 821 states the benchmark keeps) | |

The draw runs **once per simulation** (9 per search decision): at 15 µs that is 0.14 ms per decision against 17 ms in Python, with no weight on the search. The time is the state copy and the hypothesis list; nothing was optimized, because the measurement does not ask for it.

**The engine** only gained one comparison in `card_visible_to` (the second card), outside the path that the benchmark measures: alternating the binary without and with it on cpu 5, the usual benchmark gave 877,304 against 878,413 decisions/s and `--mesa` 522,250 against 523,017 (`docs/construcao.md`, "B7 on the benchmark").

**The server's `random` bot** (F13) no longer has its own draw: `goa2_bot::random::{pick_card, pick_option, pick_upgrade}` are the three choices of the `RandomAgent` (in the same order of draws) and serve the driver's `RandomBot` and the server's `bots::random`, which only translates the `Task` into them. No move changed: `server/tests/` green and F13's bot probes against Python, same seed on both servers, **0 differences outside the list** in `1x1` (326 frames, equal logs with 101 lines, `cruzar_log.py` EQUAL) and `2x2 --varia --rollback-a-cada 7` (542 frames, equal logs with 198 lines, 12 `ROLLBACK`s, 88 requests with `can_rollback`), plus the creation table (141 lines, 132 cases) equal. A first round of `2x2` gave only the known difference of the probe's `a<n>` counter (it counts turns of the wait loop) and one extra wait message; the second, 0.

**Finding about Python's draw (reproduced in B7; fixed only in the Rust in B12, 09/12/2026).** In 833 of the 4,879 games' calls the drawn deck **takes off the table a card that the hero played in the open** and puts in their hand the cards of another color upgrade (e.g.: level-2 Brogan upgraded green, with `war_drummer` in hand, and played `brutal_jab`, level I blue; the drawn world upgrades blue, with `mighty_punch` in hand, has `None` in `brutal_jab`'s slot and returns green to level I, `brogan_shield`). Cause: `_matches_reveals` only uses the revealed cards of level II and III as proof; the level I card played in public (which proves the color was **not** upgraded) does not limit the hypothesis, and `_apply_loadout_hypothesis` throws off the table every common card that the hypothesis does not have active. Rust did the same to give the same draw. Effect on the search: the drawn opponent sometimes had a past play that they did not make and a level II hand that they had not chosen yet.

**Fixed in B12 (09/12/2026), only in the Rust.** Since 09/12 the bot and the generation no longer compare with Python (the Rust is the reference), so the copied defect is fixed here and Python is untouched. Of the 833 calls, 777 took a card off the table and 56 only reordered the discard pile (which is public too). `bot/src/determinize.rs`: (1) `seen_on_table` lists the ordinary cards (red, blue, green, tier I to III) of the hero that the perspective sees on the table, the played slots and the discard pile, face up (`visibility::card_visible_to`); (2) every rung of the item ladder (`Items::Exactly`, `AtMost`, `Any`) and the draw of Min, Dodger and Snorri keep only the hypotheses that have those cards in play (`keeps`: a tier II or III card is in play when the hypothesis lists it, a tier I card while its colour was not upgraded); (3) `apply` leaves the discard pile in its order. **Why the table and not `HeroState::revealed`:** `revealed` accumulates over the hero's life and a tier I card shown in an earlier round does not say its colour is still at tier I; the cards on the table are from this round (they go back to the hand and the upgrades happen at the end of the round, `retrieve_cards` then `level_up`), so they are in the loadout that is playing. Where no hypothesis is contradicted the list is the same and the draw spends the same words as before: the 5 material search games (1,828 calls, 672 in planning, 468 with a card on the table) draw exactly what Python drew, and so do proofs 1 to 3. **Proof, by count:** the same 4,879 calls (25 games, 3,634 with a card on the table of another hero): before, 833 changed the table the perspective sees (777 lost a card, 56 reordered the discard pile); after, 0, and the view the frontend builds for the perspective is the same in all 4,879 (`bot/tests/hidden.rs`). Two situations by hand fail with the old draw (`a_tier_one_card_played_face_up_stays_on_the_table`: Brogan, level 2, upgraded green, `brutal_jab` on the table, 1,000 draws; `the_discard_pile_keeps_its_order`) and one guards against over-pruning (`with_nothing_on_the_table_both_loadouts_are_drawn`: with nothing on the table both loadouts the public allows come out). **Left as it was:** `knowledge::public_loadouts` (the dodge risk) has the same blind spot with the tier I cards; changing it would move the rule-of-thumb decisions recorded from Python (`guided.rs`, `free.rs`) and it is not the draw, so it is not in B12.


**The network.** The reference's `runs/gen1/h3-b-model` (`/var/www/html/goa2/goa2-backend.wt/ludoroo-ai/runs/gen1/h3-b-model`, 3,570,160 bytes, `weights.pt` with 3,479,141; digest `e4ddfcb5d856d1d6e83911408033921d6f7c01dc71a6a5971aacfc0b87a86d37`). **The weights do not go into git.** The model's scope lists **34 heroes**, the 32 playable plus `Knight` and `Rogue` (test heroes that `register_all_effects()` registers and that the generator counts in the scope): the translation's vocabulary and `hero_adapter_versions` have to accept both.

**The translation in Rust (B4, 09/12).** `bot/src/tensor/` (section 3.3), `bot/tests/tensor.rs` and `bot/tests/traducao.rs`, the recorder `tools/conferencia/bot/gravar_traducao.py` (in `regravar_bot.sh`) and `tests/fixtures/bot/traducao.json.gz` (53 KB: what production Python computes without a game, see below). The driver gained an optional hook in the `Observer` (`WATCH`, `step` and `settled`, off by default and with no cost when off: the random bot's benchmark and the proofs of B2 and B3 stay equal) for the tracking of the frontiers to see the state at each step of the stack.

**B4's proofs** (`cargo test --release -p goa2-bot --test tensor --test traducao`):
- **Without the engine** (`tensor.rs`, 8 tests), all against what production Python computed: BLAKE2b by hand against `hashlib` (16 vectors, outputs of different sizes); the text hash, bit by bit, for the **369 texts** (every option text of B0's material, plus JSON escapes, non-ASCII and the limits of 120 and 121 characters); the canonical JSON (12 cases); **175 vocabulary indexes** (known, unknown and missing word, in every categorical column); the **numbering of the turned cards** (2 scenarios, 34 cards, passed to the real `_GraphBuilder._cards`: equal cards, lists with a hole, only the count, a single card outside a list); the **text order of the tiles, zones and lanes of the 6 built-in maps** (`-10` before `-1`, before `0`); and the two schemas (digests and the 34 heroes).
- **Bit-by-bit check** (`traducao.rs`): the test redoes the recorded games through the driver (`Tape` plus `play`), translates **each decision root** and **each stable frontier** (at both instants, one row per hero who decided, in Python's order) and compares with the `.npz` row **tensor by tensor**: 104 tensors per move row and 93 per value row, shape, type and each of the elements (the `float32`s by their bits). The failure message says the game, the decision, the tensor, the index, the schema's column and the probable origin of the difference (the player's view, the map's topology, the request's numbers or the translation of the context). Result: **9 games (7 of the rule of thumb and 2 of the search with the network), 1,440 move rows and 932 value rows, 467,452 tensors, no difference**; the row counts also match `meta.json` (`policy_rows`, `value_rows`).
- **In the 17 games that only have `meta.json`** (9 of the rule of thumb, the 4 that B3's part 2 brought among them, and 8 of the search) the test translates the whole game, and the translation gives no error or `panic` in any of the requests (the 16 of the rule of thumb carry the 13 types, B3 proves the coverage; only the 4 new ones carry `CONFIRM_PASSIVE` and the token cleanup) and produces **the number of move and value rows of `meta.json`**: rule of thumb 2,895 move and 1,862 value in the 16 (3,957 decisions); search 688 and 333 in the 10.
- **The sanity mutation** (`a_single_changed_element_is_found_in_every_array`): a bit swapped in each of the 104 tensors of a move row and the 93 of a value row, one at a time, is **always** found, and the message starts with the tensor's name. Without it, "no difference" could be just the test not looking at a tensor.
- **Which decisions have a row.** Rule of thumb: every decision with 2 or more candidates, that is not a pass-only planning, has a request with options and is not `NONE`; `UPGRADE_PHASE` only when the recorded move has the score list (5 elements), seen by the hero who upgrades; the value has one row per hero who decided since the previous frontier (in id order), at both frontiers. Search: every search root, of any size.

**Translation benchmark** (one core, cpu 5, `nice 19`, the machine with the production generation on cpus 0-3 and 8-11 and other sessions; the 7 rule-of-thumb games that carry `.npz`: Python translates the 1,305 move rows and the 862 value rows that it records, and Rust the 1,773 decisions (the 1,305 with a row and those without) and the same 862 frontiers). **What is measured on both sides is the position up to the tables that the network reads**: in Python `encode_decision`/`encode_stable_value` (the view and the graph) plus `collate_*` (the tensors), through the production path; in Rust `Translator::policy`/`value` (the JSON view of `view.rs`, the graph and the candidates), without `row.rs` (which only packs for the `.npz`). Python: `regua.py --grupo traducao` (3 passes, cpu 7); Rust: `cargo test --release -p goa2-bot --test traducao translation_ruler -- --ignored --nocapture` (4 passes).

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| move, translations per second | 24.05; 24.61; 23.48 (41.6 ms each, the first) | 4,346; 4,259; 3,520; 3,957 (median 4,108, 243 µs; best 230 µs) | **171×** at the median, 177× best against best |
| value, translations per second | 24.80; 25.74; 24.53 (40.3 ms) | 4,393; 4,316; 3,576; 4,014 (median 4,165, 240 µs) | **168×** at the median |
| only the JSON view (one per move) | | 7,200 to 8,700 per second, 115 to 139 µs | half of the translation's time |
| allocations per translation | | **2,003** (1,949 from the JSON view and **54 from the translation**) | |

In Python, translating a position takes about 40 ms, half in the graph (`encode_*`: 20 ms) and half in the tensors (`collate_*`: 21 ms). The first version of the translation did 3,000 translations per second (340 µs, 2,525 allocations); it went to 4,300 (230 µs, 2,003) when the numbering of the cards stopped building a text per card (now the canonical JSON only of the faceless cards, in a work text reused at each call, and the position within the group in place of a count dictionary): **the translation proper makes 54 allocations per call today** (work lists and the lookup-by-id tables that the graph builds at each position) and the rest is the JSON view of `view.rs`, which B4 reused at the roadmap's request (the visibility rule stays in one place only), at 117 µs and 1,949 allocations per view. **That stays as B9's next optimization** and not as a B4 defect: when the hybrid leaf calls the translation 9 times per decision, that is ~2 ms per decision against 1.2 to 1.4 ms of the network (section 4.5): the translation becomes as expensive as the network, so it is worth reading the graph straight from the `State`, without going through the JSON view (the bit-by-bit check already exists to prove that it stays equal). **Memory:** nothing grows without a cap (the hash cache has a cap of 4,096 texts per column, the maps' one keeps at most 8 maps, and the work tables are reused at each call); the benchmark test's whole process (4 passes, the recorded games decoded and the heroes' data included) reaches **70.5 MB** (`VmHWM`), a ceiling for the translator and not its spend (I did not measure the translator alone).

**What B4 touched in the engine.** Four small points: `engine/topology.rs` (`are_connected_neutral`, neighborhood without occupants), `domain/view.rs` (10 `pub` functions: `head_fields`, `mid_fields`, `team_head`, `hero_view`, `team_minions`, `effects`, `markers`, `tokens`, `board_entities`, `hero_pieces`, `entity_locations`), `domain/wire.rs` (`option_id` `pub`) and `engine/steps/spells.rs` (the `revealed_to_chooser` mark, live game only). Engine benchmark alternating the `origin/main` binary and the tree's (cpu 5, 8 s per pass, 3 rounds of each, median of the rounds of each one's median pass, in decisions per second): the usual benchmark **471,100 against 473,691** (the machine loaded: the rounds gave 471,100, 369,619 and 863,565 before and 471,202, 473,691 and 872,044 after, equal pair by pair within the noise); `--mesa` **511,943 against 519,970**, and the 24 summary lines (`digest`) and the 20 games checked come out **identical** on both.

**The search in Rust (B8, 09/12).** `bot/src/search/` (2,426 lines: `mod.rs` the configuration, the error and `Search::run`; `engine.rs` the simulator, the descent, the continuation and the lock; `tree.rs` the tree in an arena; `key.rs` the move key; `lock.rs` `choose_root_action` and the priors' softmax; `leaf.rs` the leaf; `guard.rs` the loop guards). Port, Python function by Rust function: `engine.search` and `ISMCTSStrategy.select` in `Search::run`/`Engine::search` (validation of the root state, check of the moves, single-move root, root decided by the rule of thumb, the simulations, the most robust child, the lock); `_simulate` in `Engine::simulate` (hidden draw, descent, backpropagation); `_Simulator.advance`/`apply_ours` in `advance`/`apply_ours`; the 2-round continuation and the leaf in `continuation`/`rollout`; `Node.expand`/`select`/`update`/`should_expand` in `tree.rs`; `choose_root_action`, `_robust_child` and `_normalize_weights` in `lock.rs`; `_Fingerprint` and the caps in `guard.rs`; `HeuristicLeafEvaluator`/`public_consequence` in `leaf::{Material, public_material}`; `HeuristicPrior.score` in `Engine::scores_for` (over `Thumb::score_hand`/`score_options`). **The leaf is a one-function `trait` (`Leaf`)**: `Material` (the score `tanh(public material / 5)`) and `Recorded` (the recorded scores, for proof 2) are here; the hybrid leaf with the network is B9 and implements the same `trait`. The number of simulations is the parameter of `SearchConfig::production(n)`. The engine **did not change**; the rule of thumb gained `Thumb::for_team` (one generator for the whole team, like the single `HeuristicAgent` that Python uses as environment, continuation and prior), `Thumb::respond` and `Thumb::score_options`.

**B8's proofs** (`cargo test --release -p goa2-bot --test search --test memory`; the recorders are B0's, nothing new in Python):
- **Proof 1, the search with the material score** (`proof_1_...`): the test redoes the 5 games through the driver and, at each recorded search decision, runs Rust's search with the team's seed and compares with Python, **307 decisions** (129 simulated, 87 with a single move, 91 with the rule of thumb's favorite alone), **1,828 simulations** (10,968 fields: words of the search's generator before and after, words of the team's rule of thumb, the root's child, the depth, the leaves and the value returned), **2,486 priors**, **2,793 options and roots** (visits, sum and sum of squares), **614 moves** (the most robust child and the move after the lock; in 5 decisions the lock swaps one for the other) and the position of the team's generator at the end of each decision: **0 differences**, bit by bit. 1v1 of 9, 16 and 32 simulations, 2v2 of 9 and 3v3 of 9. The failure message points at the game, the decision, the simulation and the option. The first deviation was found and fixed in the 3v3 (the card is the same key in planning and in the card request; section "What B8 delivered" of `docs/construcao.md`).
- **The test sees:** `uct_c` from 1.4 to 1.5 brings down 743 of the 10,968 fields and 4 moves; `AdvanceLimit` with the turn cap at 1 comes out in every simulated decision. **What it does not distinguish:** `z` from 3.0 to 2.0, the minimum of 8 visits to 6 and the floor of 0.02 to 0.4 change no recorded move (the lock acts in 5 decisions, but with these samples it does not weigh on those numbers); the lock is in the 8 unit tests of `lock.rs` (the most robust, the favorites, the softmax, few visits, the favorite with no visit, the evidence that contradicts the favorite, the noise that protects it, the defense that asks for double) and in the reading of the code.
- **Proof 2, done early** (`proof_2_...`): B0's 5 games with the network (1v1 of 9 and 16 simulations, 2v2 and 3v3 of 9, **357 decisions**, 123 simulated, **1,268 simulations**, 7,608 fields, 2,698 priors, 3,055 options and roots, 714 moves) with `Recorded` in place of the network: each decision's leaf scores, in order, are handed to the simulations (the decision checks that none is left over). **0 differences.** It was not necessary to port the stable frontier (`value_boundary`): the recorded score already includes it, and the leaf's rule of thumb has a separate generator, which the tree does not read. The frontier, the value's translation and the network are B9.
- **The loop** (`a_runaway_simulation_aborts_the_decision_with_an_error`): Python has no way out: the guard raises `SearchProgressionError` or `SearchAdvanceLimitExceeded`, the error goes up through the search and **brings down the generator's game** (no fallback move). Rust returns `Err` from `Search::run`; the test sets the turn cap to 1 and sees every simulated decision of the 5 games come back with `AdvanceLimit`, and the same `Search` still decides the next one. The guards have 6 unit tests (the repeated state only on the third time, the summary that only matches with both hashes, the repeated request, the planning per hero and window, the caps of turns and forced decisions).
- **Memory** (`tests/memory.rs`, an allocator that counts live bytes): 107 decisions of 32 simulations in 3v3, all of them, not just the ones that production simulates: **at most 33 nodes** (the tree has at most `simulations + 1`: one expansion per simulation), 1,848 bytes of tree, **a peak of 76 KiB above what was alive** (the tree, the work spaces and the drawn world of each simulation), and the search **holds 21 KiB between decisions** (the spaces' capacity, which rises up to the largest decision seen and does not go past that). Three passes through the whole game, with the same `Search`: the peak and what the search holds are the same in all three, and no extra live byte is left. **Design cap:** `SearchConfig::validate` refuses more than 4,096 simulations, or 4,097 nodes of 56 bytes, 224 KiB; the guard's set of summaries does not pass 10,000 entries (the turn cap per simulation). Nothing grows with the number of decisions.

**Search benchmark** (`tools/conferencia/bot/regua_busca.py` and the ignored test `search_ruler`; Rust on cpu 5, Python on cpu 6, `nice 19`, the machine with the production generation on cpus 0-3 and 8-11, other sessions and an average load of 17: **order of magnitude**). The positions are 12 planning decisions per table, one in two, of the rule-of-thumb games `h-1v1-arien-brogan`, `h-2v2-min-emmitt-dodger-mortimer` and `h-3v3-razzle-min-gydion-nebkher-tali-emmitt` (the same on both sides: Rust redoes the game by the recorded moves, Python plays it). In each one it runs the production search (the rule of thumb playing for everyone, 2 rounds, the material score, the lock and the decided root skipped with fewer than 16 simulations) with 9, 16 and 32 simulations; only the search is timed, on one core, with no hook at all (Python counts the simulations through a one-line wrapper). Best of 5 passes in Rust (the median ends up 4% to 27% above), best of 2 in Python (the first pass came out up to 2× slower than the second). "Simulations per second" is that of the decisions that simulated (with 9 simulations, 5, 9 and 7 of the 12 positions of 1v1, 2v2 and 3v3 come out without simulating: a single move or a lone favorite); "ms per position" is that of the 12.

| Table and simulations | Python (sim/s) | Rust (sim/s) | Rust ÷ Python | Python (ms per position) | Rust (ms per position) |
|---|---|---|---|---|---|
| 1v1, 9 | 10.4 | 3,910 | 377× | 507 | 1.34 |
| 1v1, 16 | 9.6 | 4,165 | 434× | 1,669 | 3.84 |
| 1v1, 32 | 8.9 | 4,165 | 467× | 3,587 | 7.68 |
| 2v2, 9 | 1.48 | 262 | 177× | 1,525 | 8.60 |
| 2v2, 16 | 1.50 | 266 | 177× | 10,664 | 60.3 |
| 2v2, 32 | 1.37 | 288 | 210× | 23,320 | 110.9 |
| 3v3, 9 | 1.64 | 441 | 268× | 2,282 | 8.50 |
| 3v3, 16 | 1.67 | 418 | 250× | 8,776 | 35.1 |
| 3v3, 32 | 1.74 | 420 | 242× | 16,877 | 69.9 |

With 9 simulations, what production runs, the search stays at **1.3 to 8.6 ms per decision** against 0.5 to 2.3 s in Python. **Where the time goes in Rust** (the 5 passes of 32 simulations, the three tables together): the rule of thumb's answer to the environment (`respond`) 48%, the engine (`process_stack`) 32%, the environment's planning 15%; the hidden draw 0.2%, the prior's score 0.2%, the material leaf 0.02% and the loop guards almost nothing (590 thousand cheap summaries and 15 full ones in the 5 passes, against the fifth of each simulation that the JSON serialization cost in Python). **The bottleneck is the rule of thumb (B3b), not the search:** at the 2v2 table (Min, Emmitt, Dodger, Mortimer) `respond` is 59% of the time, and inside it the `SELECT_NUMBER` requests (358 µs per answer, 3,054 answers) and `SELECT_CARD_OR_PASS` (334 µs, 1,449) account for 87% (the rule of thumb's rehearsals clone the state and play the text forward); that is why the 2v2 table stays at 260 to 290 simulations per second, **below 3v3** (420 to 440), and the ratio against Python falls from 380-470× (1v1) to 180-210×. It is where a B3c would optimize; it stays outside B8. The cost per simulation grows with the table (0.24 ms at 1v1, 3.5 ms at 2v2, 2.4 ms at 3v3), and in Python too (0.10, 0.69 and 0.60 s).

**What B8 found.** (1) The card is the same key in the tree both in planning (`choice` among the hand's cards) and in a `SELECT_CARD`/`SELECT_CARD_OR_PASS` (the id); treating them as two keys duplicated the child and shifted the draw from the first simulation in which the same node was reached in two ways. (2) Python's `rng.choice` spends a word even with a single candidate: the word count only closes if every selection draws. (3) With the environment, the continuation and the prior of a team in the same `HeuristicAgent`, **the prior's score does not draw and the environment's answer draws from the same generator as the continuation**; that is why the team's rule of thumb is a single one. (4) A node's prior score is only computed when the tree expands it (the order of the opening); the nodes that the descent only crosses are not scored.

**The hybrid leaf in Rust (B9, 09/12).** `bot/src/search/hybrid.rs` (398 lines: `HybridLeaf`, `NetValue`, `StableValue`, `Reach`) and `bot/src/tensor/direct.rs` (869: the value graph read straight from the `State`). The search and the translator only opened up what the leaf asks for: `Decision` and `LeafAt::decision` (the decision where the continuation stopped), the computations `terminal_reward`, `continuation_key` and `legal_keys` as free functions, `Translator::value` (direct) and `value_json` (the reference). Recipe and pitfalls in `docs/construcao.md`, "What B9 delivered". The engine did not change. The leaf does what `HybridLeaf.evaluate` does: if the continuation's position is already a stable frontier, the network evaluates it without copying anything (433 of the 1,268 leaves of proof 2); otherwise it copies the state and the **leaf's own rule of thumb** (a `Thumb::for_team` seeded with the team's environment seed, which lives the whole game and spends words only there: in the generator it is a `HeuristicAgent` separate from the `policy`) applies the continuation's move and plays to the next frontier (835 of the 1,268); if someone wins along the way, the score is +1 or -1 with no network (0 of the 1,268, but the end-of-game test covers it). The score is the searcher's (`root_viewer`).

**B9's proofs** (`cargo test --release -p goa2-bot --test search --test traducao --test hybrid`; the recorders are B0's, nothing new in Python):
- **Proof 2, with the real frontier** (`proof_2_...`): B0's 5 games with the network, 357 decisions (123 simulated, 104 with a single move, 130 with the lone favorite), **1,268 simulations, 7,608 fields, 2,698 priors, 3,055 options and roots, 714 moves, 0 differences**: the recorded score goes in place of the network's arithmetic, and the stable frontier, the copy, the leaf's rule of thumb and its generator are Rust's. **The leaf generator's words are the ones recorded after each of the 1,268 leaves** (the recorded ones come as `[score, words before, words after]`), which proves that the leaf has its own generator, spends the same as Python and does not touch the team's.
- **Proof 3, with Rust's network** (`proof_3_...`): the same, with the score from Rust's network. **357 decisions followed Python's path and 0 left it**; the 1,268 leaves were compared with the recorded one and all 1,268 stayed within the network's tolerance (`|a-b|/max(1,|b|) ≤ 1e-5`), **the worst at 1.01e-6**; **0 different moves** of 357 (none to examine, none to explain by a tie: the table that the test's report prints for each different move stays empty). Since the network's scores move the last bit and the search does not amplify them, no resynchronization mechanism was needed.
- **The end of the game** (`the_hybrid_leaf_scores_a_finished_game_without_the_net`): in a recorded complete game, starting from the last 60 decisions, the leaf reaches the end of the game before the next frontier in 4 and gives exactly +1 or -1 without asking for the network; in the other 56 it reaches a frontier and asks for the network.
- **The translation stays equal** (`traducao.rs`): the tensors equal to Python's bit by bit, as in B4 (the same 9 games, 2,372 rows), and the direct reading of the `State` gives **the same position** (`Translated`, what the network reads) as the JSON view at **every** frontier of every game that the check translates (the 26: the 862 value positions of the 7 rule-of-thumb games with `.npz`, those of the 2 search games with `.npz` and those of the 17 that only have `meta.json`); the test that swaps one bit of each tensor still finds them all.
- **The input cap** (`a_position_over_the_leaf_ceiling_is_refused_not_evaluated`): with the proposed cap the leaf accepts the 6 positions of a 5x5 table that the test searches and with the cap at 1 it refuses the first leaf with `SearchError::Value`, evaluating nothing.

**Value translation benchmark** (one core, cpu 5, `nice 19`, the machine with the production generation on cpus 0-3 and 8-11 and other sessions; the same 862 frontiers of B4's benchmark, `traducao.rs translation_ruler`, 4 passes, the direct reading and the JSON view measured side by side in the same pass): **order of magnitude**.

| | Python | Rust, JSON view | Rust, direct reading |
|---|---|---|---|
| value, translations per second | 24.8 (40.3 ms) | 3,819 to 4,519 (median ~4,200) | **17,228 to 20,590** (median ~19,200) |
| microseconds per translation | 40,300 | 221 to 262 (median ~238) | **48.6 to 58.0** (median ~52) |
| allocations per translation | | 1,990 | **0.1** (4.6 in the first pass, which warms up the scratch) |

The direct reading is 4.6 times faster than the JSON view and about 775 times Python (the value translation was 40 ms per position there). Inside the leaf, the translation weighs 48 to 91 µs, 3% to 4% of its time.

**B9's memory** (`bot/tests/hybrid.rs`, the allocator that counts live bytes, peak and allocations; the production search of 9 simulations with `skip_settled_roots`, the h3-b network and the hybrid leaf, one search, one team rule of thumb and one leaf per table, 6 passes through the same planning positions; 1x1, 2x2 and 3x3 of the recorded games and a 5x5 played by the production rule of thumb for 2 rounds, which no recording covers; the numbers change from one run to another by a few KiB, because the leaf's generator continues from where it stopped):

| Table | positions (searched) | leaves in the 1st pass | fixed (translator and leaf) | network scratch | everything that stays alive after 6 passes | peak per decision | allocations per leaf (translation and network) | largest position |
|---|---|---|---|---|---|---|---|---|
| 1x1 | 24 (12) | 108 | 215 KiB | 1,479 KiB | 1,861 KiB | 1,553 KiB | 103 (0.00) | 625 records, 3,723 links, 1,389 KiB |
| 2x2 | 23 (7) | 63 | 215 KiB | 1,579 KiB | 1,990 KiB | 1,668 KiB | 207 (0.00) | 636, 3,791, 1,430 KiB |
| 3x3 | 24 (10) | 90 | 216 KiB | 1,668 KiB | 2,134 KiB | 1,750 KiB | 831 (0.80) | 670, 3,938, 1,532 KiB |
| 5x5 | 24 (16) | 89 | 216 KiB | 2,144 KiB | 2,630 KiB | 1,995 KiB | 1,540 (0.31) | 694, 4,228, 1,839 KiB |

What stays alive is almost only the network's scratch (1.4 to 2.1 MB) and it **does not grow**: the last of the 6 passes leaves no more than 1.3 KiB extra alive in any table (the test requires less than 64 KiB), and the scratch only rises when a position larger than the ones seen shows up (in the first two passes, and 296 KiB in the third of the 5x5). The search holds 5 to 11 KiB between decisions and the leaf, less than 1 KiB. **Allocations:** the translation and the network do not allocate once warmed up (0.00 to 0.8 per leaf, the few are the scratch rising); the 100 to 1,500 allocations per leaf that the allocator sees are from the state copy (4 blocks) and, above all, from the rule of thumb playing to the frontier (B3's rehearsals), the same arithmetic that the continuation does. No change to them was made here.

**The network scratch up to the cap** (`the_net_scratch_follows_the_input_size_and_the_leaf_ceiling_refuses_the_rest`): the largest measured 5x5 position (694 records, 4,228 links) repeated k times side by side (the position stays valid) gives the scratch size beyond the games: k = 1, 2, 3, 4, 8, 15 ask for 1,839, 3,669, 5,554, 7,328, 14,646 and 27,542 KiB (10,410 records and 63,420 links at k = 15, where the links reach the network's cap of 65,536 before the records reach 16,384), **linear** growth, and the network takes 2.7, 6.0, 8.9, 11.2, 28.7 and 55.3 ms. **Proposed input cap for the Pi:** 2,048 records and 12,288 links (`NetValue::with_ceiling`), three times the largest measured 5x5 and 2.7 times the largest of B0's 536 rows; it fits in about 5.5 MiB per thread (section 4.4). The network engine's cap did not change.

**Benchmark of the search with the hybrid leaf** (`tools/conferencia/bot/regua_hibrida.py` and the ignored test `hybrid_ruler`; Rust on cpu 5, Python on cpu 6, `nice 19`, the machine with the production generation on cpus 0-3 and 8-11, other sessions and an average load of 12 to 15: **order of magnitude**). The positions are the 12 planning decisions per table, one in two, of the search benchmark (the same games `h-1v1-arien-brogan`, `h-2v2-min-emmitt-dodger-mortimer` and `h-3v3-razzle-min-gydion-nebkher-tali-emmitt`), the search is the production one (9 simulations, 2 rounds, lock, `skip_settled_roots`) with the h3-b network on one thread and the hybrid leaf. "Decisions" are the 12 positions, searched or not (most come out without a simulation: the rule of thumb's lone favorite, or a single option). Best pass of 5 in Rust (after a warm-up one) and of 2 in Python.

| Table | positions searched | simulations (leaves) | Python (decisions/s) | Rust (decisions/s) | Rust ÷ Python | Python (ms per decision) | Rust (ms per decision) |
|---|---|---|---|---|---|---|---|
| 1v1 | 7 of 12 | 63 | 1.41 | **79.2** | 56× | 708 | 12.6 |
| 2v2 | 3 of 12 | 27 | 0.83 | **43.6** | 53× | 1,208 | 22.9 |
| 3v3 | 5 of 12 | 45 | 0.45 | **41.1** | 92× | 2,245 | 24.3 |

In simulations per second (the 9 of 2 rounds, with the network at each leaf): Python 7.4, 1.9 and 1.7; Rust 416, 98 and 154. Python's first pass is 2 to 2.5 times slower than the second (cold cache of the `HashCache` and the tables; 0.58, 0.33 and 0.37 decisions per second), so the ratio against the first pass would be 110× to 137×.

**The time of each leaf, broken down** (what the design asked for in section 3.7; in Python the functions wrapped by timers; in Rust, the translation and the network timed inside `Timed`, and "rule of thumb and copy" is what is left of the leaf):

| | Python 1v1 | Python 2v2 | Python 3v3 | Rust 1v1 | Rust 2v2 | Rust 3v3 |
|---|---|---|---|---|---|---|
| leaves, % of the search's time | 33% | 10% | 10% | 80% | 21% | 37% |
| per leaf, total | 44.7 ms | 56.3 ms | 60.4 ms | 1,924 µs | 2,148 µs | 2,395 µs |
| rule of thumb and copy | 1.4 ms | 6.3 ms | 13.6 ms | ~0 µs | 71 µs | 238 µs |
| translation | 24.8 ms (graph 12.9, tensors 11.9) | 31.4 ms | 27.8 ms | 48 µs | 66 µs | 91 µs |
| network | 18.5 ms | 18.7 ms | 19.1 ms | 1,876 µs | 2,012 µs | 2,065 µs |
| the rest of the search, per leaf | 90 ms | 481 ms | 538 ms | 481 µs | 8,039 µs | 4,092 µs |

**What the benchmark says.** In Python the leaf is 10% to 33% of the decision's time and the rest is the rule of thumb and the engine playing the simulations; the translation (25 to 31 ms) weighs more than the network (18.5 to 19.1 ms, what PyTorch does by itself). In Rust the translation vanishes (48 to 91 µs) and the **network becomes 86% to 98% of the leaf's time** (1.9 to 2.1 ms: more than the 1.2 to 1.4 ms of the network-alone benchmark, in section 4.5, because the machine is loaded and the leaf's positions are the largest). At 1v1, where the leaf barely plays anything up to the frontier (rule of thumb and copy: less than 1 µs per leaf) and the rest of the search is cheap, the network is 80% of the search's time, and **the next bottleneck is the network's arithmetic**, not the translation or the search; the gain over Python stays between 53× and 92×. At 2v2 and 3v3 the rule of thumb and the engine, not the leaf, are still 63% to 79% of the time.

**What B9 found.** (1) The leaf has its **own** rule of thumb: in the generator the environment, the continuation and the prior are one `HeuristicAgent` and the leaf uses another, with the same seed and another generator, and the words that it spends are only checked by proof 2 (the team's do not change); tying the leaf to the team's `Thumb` would make the team's generator advance extra and would shift the search from the first leaf played onward. (2) The leaf's `_Simulator` is born **without** "our" heroes: the first move (that of the decision where the continuation stopped) comes out of the continuation's rule of thumb and all the following ones from the environment's, but the two are the same agent with the same generator, so the arithmetic is one. (3) Proof 3 did not need a resynchronization: Rust's network errs by at most 1.01e-6 on the leaves and that error does not change a move in the 357 decisions. (4) The JSON view was half the time and 98% of the allocations of the value translation; reading the `State` directly cost ~870 lines and a rule to maintain in both paths (the check compares the two at every frontier). (5) The network's scratch grows linearly with the position, and the design's worst case (~90 MB) was pessimistic: 1.5 KB per record and 0.5 KB per link give 3.1 MB for the largest 5x5 and the measurement is 1.8 MB.

**The generator in Rust (B10, 09/12).** `bot/src/generate/` (2,283 lines with the binaries: `agent` the production agent, `arena` the gate and the pairwise strength yardstick (`--opponent classic`), `game` one game, `plan` which games, `run` threads and resume, `seed` seeds and identity, `writer` what gets written), the `gerar` and `portao` binaries, and `Memos` in the rule of thumb. The full recipe (the command, the gate, the yardstick) is in `docs/construcao.md`, "What B10 delivered". Each thread plays one game at a time, from `create` to the published folder; the two teams are two `SearchBot`s (one per team, `SearchConfig::production`, `skip_settled_roots`, the three rules of thumb of `_hybrid_agent`, the `HybridLeaf<NetValue>` leaf), and the `Writer` records, with the driver, the move rows (one per search root), the upgrade rows (the target is the rehearsal's `softmax`) and the value rows (one per hero at each stable boundary). A search error drops the game (as in Python); a game that errors or panics becomes a line in `falhas.jsonl` and the run goes on; resuming is running the same command (a game with a finished folder is not redone); what each thread holds is bounded by construction.

**Record of the check against Python** (done before the scope change; `tools/conferencia/bot/conferir_geracao.py`, game by game: the `meta.json` minus the identity, the move list and every tensor bit by bit):
- **Python games generated on purpose, the same seeds** (`gen1_selfplay_npz --hybrid --iterations 9 --workers 1`, h3-b, the 32 heroes): **5 of 5 identical, 14,482 tensors**, 1v1 (seed 7000), 2v2 (400044, 400104) and 3v3 (400049, 400060). Python took 40.0, 9.7, 12.8, 23.8 and 23.8 minutes; Rust, 10.1, 3.70, 3.32, 6.91 and 6.41 s on one PC core. The same 5 generated on the M3 Pro Mac (aarch64) come out **identical to the PC's** (x86_64), bit by bit.
- **Python's production folder** (`runs/gen1/d2b`, revision `6f73357`, read only; processes that play many games): of the 158 games it has between seeds 400000 and 400199 (51 2v2 and 107 3v3), **124 identical (378,814 tensors) and 34 different** after the `Memos` fix; it was **104 and 54** before. Of the 34, 10 differ already in the first 3 moves and 17 in the first 11. **Not verified:** the cause, which the evidence points at the history of the Python process (the text notebooks keep what the worker's first game saw; Rust redoes them per game). The verification (running Python one process per game on the 34 seeds) was interrupted by the scope change, with 8 seeds launched and none finished.
- **How the difference appeared and was found** (game 400034, the Python folder recorded by B0's recorder): the first leaf's value of decision 3 came out 0.8245 in Python and 0.8685 in Rust, with the Rust net equal to PyTorch (4e-7) on the tensors Rust translated; the translated tensors differed in 4 Whisper fields (the current card and the hand); Crimson Trail's score was 20 in Rust and 6 in Python, because Python had stored, in an earlier leaf, that its text opens with a plain attack and never read it again. With the per-game `Memos`: 423 simulations with the 2,538 fields equal, 900 priors, 1,020 options and roots and the 240 moves equal (3 where the lock swapped the most robust child, as in Python).
- **The status-page measures on the 158 common games** (`medidas_geracao.py`): red and blue wins **80 and 78** in Python against **79 and 79** in Rust; rounds per game **6.67** against **6.69**; move rows per game **603.8** against **607.4** and value rows **299.2** against **301.2**; firm slice (target of 0.6 or more in the first 64 rows) **100%** on both.
- **The 30-in-60 gate** (`portao`, 3 threads, 9 simulations, 3v3, seeds 50000 to 50029, the 32 heroes): **54 of 60** with the generator's search and **52 of 60** with the `d2_vs_heuristic.py` one (without the learned root prior). It passes on both, with room.
- **The pairwise strength yardstick** (`portao --opponent classic`, the classic material search on the other side, 9 simulations each, 3v3, seeds from 50000, the 32 heroes). **315 of 600 (52.5%, 95% Wilson interval 48.5% to 56.5%)** with 300 pairs, in 17.6 min on 4 threads (peak 23.1 MB): the h3-b agent with the hybrid leaf is level with the classic search at the same 9 simulations, not clearly stronger (the first 30 pairs: 27 of 60). This is the shape of Jonathan's yardstick (`gen1_arena --mode hybrid --format 3v3 --iterations 9`, no clock, `--first-seed 50000`), but with Rust's seeds and one `SearchBot` per team, so it is not game-by-game comparable with the Python arena.
- **Training reads what Rust generates.** With 200 games generated by `gerar` (seeds 400000 to 400199, `--formats 3v3,3v3,2v2`, all 32 heroes, h3-b, 9 simulations: 127 3v3 and 63 2v2 games for training, 10 for validation, 659 MB), `train_gen1_npz --parent runs/gen1/h3-b-model --token-width 64 --state-width 128 --candidate-width 64 --layers 2 --steps 200 --chunks-per-step 4 --eval-chunks 40 --device cpu` (cpus 4, 6 and 7, 6.4 s per step) read the 2,887 training chunks without error, trained and exported the model. On the held-out set (40 chunks from 10 games), before and after: policy cross-entropy **0.829 to 0.489**, value BCE **0.910 to 0.816**, auxiliary loss **0.409 to 0.183**, value accuracy 0.468 to 0.452 (10 games only: the noise is larger than the difference). The architecture widths must be passed (h3-b uses 64, 128 and 64 with 2 layers; without them the trainer rejects the parent with "Gen1 parent architecture does not match trainer configuration"). This confirms the interface: the generator's format is what training reads, end to end, with no conversion.

**B10's benchmark and memory:** in `docs/construcao.md`, "B10 on the benchmark". Summary: one PC core does **356 games per hour at 1v1, 973 to 1,084 at 2v2 and 521 to 562 at 3v3** (the same seeds that Python does at 1.5, 4.7 to 6.2 and 2.5, 157 to 238 times faster); 4 threads do **2,363 per hour at 1v1, 2,840 at 2v2 and 1,344 at 3v3**, and **2,110 on the mix production plays (3v3,3v3,2v2; a long run of 1,500 games with no failure)**; the peak is 42 to 53 MB on one thread and ~40 MB more per thread (174 MB in the long run, with no growth). Where the time goes (12 games, one core): the net 29%, the search with the continuation 45%, recording 20.5%, value translation 1.1%.

**What B10 found.** (1) The rule of thumb's text notebooks are process-global in Python and are not pure (`_PLAIN_TEXT_EFFECTS` keeps, per effect, what the first step of the text was the first time, and Crimson Trail's changes with the empty spawn points): B3's per-agent `Thumb` left Python's trail in games with Whisper, Gydion and Ignatia, and B0's proofs did not show it because the 10 recorded games do not go through it (this section's "Not confirmed", resolved: the hypothesis was right and B0's measure lacked coverage). The server's agent had the same split until B12 (09/12), when it started to share one `Memos` per game as the generator's does. (2) A stack overflow in the engine (the radius aura and the topology asking each other forever) that Python sees as `RecursionError` and Rust as a process abort: B10's guard treats it as Python does, at no cost on the engine benchmark. (3) The format training reads did not change and Python training reads it. (4) The net and the search with the continuation are 74% of the time; recording, 20%.

## 4. The network on the three targets

### 4.1 What the network is

h3-b: 846,378 numbers (3.5 MB), all in 32 bits. A graph network: each piece and each link becomes a vector of 64, two rounds of message passing along the links, a summary of 128 and two heads (moves and who wins). Only the "who wins" path, the only one that the hybrid search uses, is 767,209. Operations: matrix multiplication, ReLU, lookup table, sum per destination, average, tanh. No attention or normalization layer.

A 2v2 position has ~640 pieces (572 are map tiles) and ~3,700 links (3,473 fixed by the map). Measured on B0's rows (B5): 624 pieces and 3,752 links at 1v1, 632 and 3,826 at 2v2, 763 and 4,805 in a 2v2 on the larger map (696 tiles). The average of 2,268 candidates over 320 move rows gives 7 per decision.

### 4.2 The options

| Option | In plain terms | Pros | Cons |
|---|---|---|---|
| **A. Hand-written arithmetic in Rust** | write in Rust the same arithmetic that PyTorch does, reading the weights from a simple file | does not touch the Python model; no external library; the same code on the three machines; minimal memory; allows shortcuts that only hold for our network | every architecture change in Python has to be repeated in Rust (the check of section 3.4 catches the omission); no graphics card |
| **B. `tract`** | a ready-made network engine, all in Rust, which reads the network in a standard format (ONNX) | we do not write the arithmetic; runs on the three machines | requires the fix in the Python model (below) and installing export packages; performance on our network **not confirmed** |
| **C. `ort` (ONNX Runtime)** | Microsoft's network engine | the most used; uses the graphics card | the same fix and the same packages; the binaries ask for a library that the PC does not have (libc++, checked again); binary for the Pi **not confirmed** |

What tickets 03 and 05 already said, and what I checked now:
- **The network does not export as it is.** Confirmed by running: `torch.export` fails at `models/shared_encoder/model.py:159` (the loop over `torch.unique(...).tolist()`). The fix is to walk the fixed list of the 12 link pairs with a dense sum: the same math, a different last bit. The ONNX exporter itself was not tested: `onnx`, `onnxscript` and `onnxruntime` are not installed in the reference environment.
- **Latency:** ticket 03 found no published number for a network of this size. Now there is the baseline: 24 to 31 ms per evaluation in PyTorch, batch of 1.
- Ticket 03's "third way" (hand-written arithmetic) is option A.

### 4.3 By target

| Target | What for | Recommendation |
|---|---|---|
| PC (Ryzen 5700X3D, RTX 5060 Ti) | generation at scale, training, server | option A on the CPU, one evaluation per thread. The card is left for training; using it in the generation is decision 7 |
| Mac M3 Pro | generation, server | option A, the same code |
| Pi 4, 1 GB | server and live bot (decision 6) | option A, the same code; generation makes no sense there |

Why the graphics card does not come in now: a batch of 1 does not pay off on a card, and gathering batches requires a central evaluator receiving positions from many games at once. It is ticket 03's design and it remains possible: the search calls the network at a single point. It is worth it if, with the rest in Rust, the network comes to dominate the time and option A is already at the limit. That is measured, not decided now.

The shortcut that option A allows, **done and measured in B5**: the first arithmetic of each link is linear in three parts (source, destination, link), so the source part and the destination part are computed once per piece and only summed per link; the second arithmetic runs once per destination over the sum. It is the same math with a different rounding in the last bit (section 3.4). Result and numbers in section 4.5.

### 4.4 Memory budget on the Pi

The Pi has 1 GB for the whole system. Proposal: the server process with the bots stays within **200 MB**, measured by a test that plays a 3v3 game of bots and reads the memory peak.

| Item | Size | Basis |
|---|---|---|
| Network weights | 3.5 MB | measured: the exported file is 3.41 MB; in memory 3.52 MB (the embedding tables folded into the first layer) |
| Network scratch per thread | 3.1 MB | measured (B5): reserved after evaluating the 536 rows, the largest with ~760 pieces and ~4,800 links; the input has a cap (16,384 pieces and 65,536 links in total, 4,096 candidates), which leaves the worst case at about 90 MB (back-of-the-envelope: 1.5 KB per piece and 0.5 KB per link with columns, plus the temporary vector) |
| Network and translation scratch per thread, in the search (B9) | 1.4 to 2.1 MB of the network, plus 0.2 MB of the translator and the leaf | measured by the allocator (`bot/tests/hybrid.rs`), after 6 passes through the positions of 1x1, 2x2, 3x3 and a played 5x5: the network 1,479 / 1,579 / 1,668 / 2,144 KiB; the search 5 to 11 KiB; the largest position seen has 694 records and 4,228 links (1,839 KiB of scratch); nothing grows after the first two passes |
| Copied states per thread | below 1 MB | **estimate**; the size of the `State` in 3v3 was not measured (the copy is 4 blocks on the heap, section 6.1); the peak per decision of the 9-simulation search with the network, 1.5 to 2.0 MB above what was alive, is almost all the network's scratch the first time |
| Search tree per thread | fixed cap on nodes | the tree is discarded at each decision; the cap is the number of simulations times the depth |
| 4 search threads | ~20 MB | sum of the three above |
| Fixed data (heroes, maps, effects, binary) | tens of MB | **not confirmed** |

**Leaf input cap, proposal for the Pi (B9).** The network's scratch grows linearly with the position: the largest 5x5 position seen repeated 1, 2, 3, 4, 8 and 15 times (the position stays valid) asks for 1,839, 3,669, 5,554, 7,328, 14,646 and 27,542 KiB, with 694 to 10,410 records and 4,228 to 63,420 links (the links reach the network's cap of 65,536 before the records reach 16,384), and 2.7 to 55 ms per evaluation. The back-of-the-envelope above (1.5 KB per record and 0.5 KB per link) would give 3.1 MB for the largest 5x5; the real one is 1.8 MB, so the worst case of ~90 MB is pessimistic, but a position of 16,384 records and 65,536 links together was not built. **Proposal:** `NetValue::with_ceiling(2048, 12288)`, three times the largest 5x5 position measured here and 2.7 times the largest of B0's 536 rows (~760 records and ~4,800 links, section 4.5); it fits in **about 5.5 MiB of scratch per thread** (measured at 2,082 records and 12,684 links: 5,554 KiB). With 4 search threads: weights 3.5 MB + 4 × (5.5 of scratch + 0.2 of the translator and the leaf + 0.02 of the search) ≈ 26 MB for the network and the search, and about 170 MB of the 200 are left for the rest of the process. Above the cap the leaf returns `SearchError::Value` and whoever calls decides; the network engine's cap (`MAX_RECORDS`, `MAX_EDGES`) did not change.

**Adopted in B11b (09/12).** The live server turns the cap on by default (`GOA2_HYBRID_MAX_RECORDS=2048` and `GOA2_HYBRID_MAX_EDGES=12288`, both at `0` use the network's own cap) and a position above it becomes `fallback=error` (the rule of thumb decides); Python has no cap (an intentional difference). Measured on the server (Mac): the peak follows the search threads, ~2.3 MB each (`GOA2_BOT_SEARCHES × (1 + workers)`); 8 games at the same time stayed at 59 MB with 24 threads, 63 MB with 18 and 168 MB with 72, flat after the first 20 s. On the Pi, **estimate**: 2 searches × (1 + 2 workers) = 6 threads, about 14 MB plus the weights' 3.4 MB, and 33 MB in the worst case of the cap; the Pi was not measured.

Rules that come out of here: the tree has a maximum number of nodes, allocated once; the deadline-based search also has a simulation cap; no cache grows without a limit (the Python ones that have no cap are listed in section 6). For comparison: a Python search process takes 400 to 580 MB.

### 4.5 The hand-written network: what is ready and the benchmark (B5, 09/12)

**What exists.** `bot/src/net/` (crate `goa2-bot`, no new library, no `panic` on data from the file or the position): `Net::load` reads the weights file, checks signature, architecture, the shape of each tensor, size and CRC and refuses a non-finite weight; `Net::value` (the value head, `tanh`, the hybrid search's path) and `Net::policy` (one logit per candidate) are the two entry points, over a `Scratch` that the caller reuses (after the first position of a given size, evaluating does not allocate). The `goa2-net-v1` file (3.41 MB, a single model, h3-b, digest `e4ddfcb5d856...`) is written by `tools/conferencia/bot/exportar_rede.py`, which **refuses** what Rust does not implement (architecture, module structure and `forward` code checked by a seal; recipe and pitfalls in `docs/construcao.md`). `tests/fixtures/rede/` keeps the file and the copy of `manifest.json`; `bot/tests/net.rs` checks that one matches the other.

**The arithmetic.** The same math as PyTorch, with the sum rearranged: embeddings folded into the first layer of each encoder; the message's first layer split into source, destination and link (one multiplication per piece instead of one per link; the link without columns is a single vector per type); the second layer once per destination over the sum of the first one's outputs (plus count times the bias); only the pieces that are an endpoint of some link of the type enter the projections. The multiplication kernel works with two rows at a time and blocks of 16 columns with the accumulators in registers. There are two paths with the **same order of summation** (so the same bits): the portable one (SSE2 on x86_64, NEON on the M3 Mac and the Pi 4) and, on x86_64 with AVX2, the same code compiled with AVX2, chosen at each call (`is_x86_feature_detected!`). That is the crate's only `unsafe` (two calls), justified by the measurement below (1.65× on the PC).

**Parity check** (section 3.4): 536 rows, largest scaled difference 8.9e-6 on the move and 7.7e-7 on the value, in both paths.

**Benchmark.** The same 536 rows of B0 (the real 1v1, 2v2 and 3v3 positions), a batch of 1 at the real size, one thread, only the network's arithmetic (the batch assembly stays out on both sides). Work PC (Ryzen 5700X3D, cpu 5, the generation running on cpus 0-3 and 8-11 and other sessions on the neighbors; the smallest pass average over 5 alternating rounds counts), ms per evaluation:

| Table | Head | Rows | PyTorch | Rust portable (SSE2) | Rust with AVX2 | PyTorch ÷ AVX2 |
|---|---|---|---|---|---|---|
| 1v1 | value | 60 | 18.0 | 2.04 | 1.24 | 14.5× |
| 1v1 | move | 77 | 19.4 | 2.09 | 1.25 | 15.6× |
| 2v2 | value | 84 | 18.8 | 2.28 | 1.41 | 13.3× |
| 2v2 | move | 129 | 20.2 | 2.35 | 1.42 | 14.3× |
| 3v3 | value | 72 | 18.7 | 2.26 | 1.39 | 13.5× |
| 3v3 | move | 114 | 20.1 | 2.30 | 1.40 | 14.5× |

PyTorch here (18 to 20 ms) is smaller than the 26 to 31 ms of section 1.2 because it is only `forward_policy` and `forward_stable_value` with `torch.inference_mode`, over rows already trimmed, and because the 1.2 measurement was made with the machine more loaded; against the 26 to 31 ms, the gain is 20 to 25 times. The move head costs almost the same as the value one because the graph (~4,000 links) dominates; the difference between the two heads is ~0.01 ms. A step-by-step account from the first version (3.5 to 3.9 ms) to here is in `docs/construcao.md` ("The hand-written network"). If the hybrid search does ~100 simulations per decision, the network comes to cost ~140 ms per decision per thread (to be checked in B9), against 1.9 to 2 s in PyTorch.

**Memory.** Weights 3.52 MB; scratch 3.09 MB reserved after evaluating all the rows (the largest cases, ~760 pieces and ~4,800 links); input cap at 16,384 pieces and 65,536 links in total (worst case of the scratch at about 90 MB). The whole benchmark program, with the 536 positions and the `.npz`s read into memory, stays at a 77 MB peak (`VmHWM`).

**How to measure on the three machines** (the binary looks for the weights in `tests/fixtures/rede/` starting from the `bot` package's folder):
- PC: `taskset -c 5 nice -n 19 cargo run --release -p goa2-bot --example regua_rede -- 3` (and `-- 3 --portatil` for the Mac and Pi path); PyTorch: `tools/conferencia/bot/regua_rede.py 3` with the reference environment (`CUDA_VISIBLE_DEVICES=""`, `PYTHONHASHSEED=0`).
- Mac M3 Pro: `cargo run --release -p goa2-bot --example regua_rede -- 3` (macOS does not pin a core: close what you can and repeat 3 times, the `min ms` column counts). The arithmetic is the portable one, with NEON (4 floats per register, like SSE2); what is expected from the PC's number is something between the portable column and the AVX2 one, **to be measured**.
- Pi 4: `cargo build --release -p goa2-bot --example regua_rede` (there or on the PC, with `--target aarch64-unknown-linux-gnu`), copy `target/release/examples/regua_rede` and the `tests/fixtures` folder to the same structure (`bot/` next to `tests/`, or run `cargo run` inside the repository), and `taskset -c 3 ./regua_rede 3`. At the end the program prints the scratch and the memory peak; the budget of section 4.4 is 200 MB for the whole process. The expected number on the Pi 4 (Cortex-A72, 4 floats per register, no AVX2) is **not measured**; the PC's portable arithmetic is the lower limit of the estimate: the A72 does fewer operations per cycle and runs at ~1.8 GHz, so count on an order of 10 ms per evaluation.

## 5. The exchange format with training

**It does not change.** What the generation writes today, per game, in a folder:

- `policy-NNNNN.npz` and `value-NNNNN.npz`: chunks of up to 64 rows, in chronological order. 202 arrays in the move one and 191 in the value one, with names `t/<PIECE>/<field>`, `r/<LINK>/<field>`, `d/`, `c/`, `v/`, plus `policy_targets` or `red`. Types: float32, int64 and bool. Within the chunk the rows are padded up to the largest size (−1 in the indexes, 0 in the rest). Zero-width arrays exist and are required.
- `meta.json`: teams, seed, winner, rounds, counts of rows and chunks, `format` (`goa2-gen1-npz-v1`), the two schema digests, the game's identity and the move list (`moves`).
- The folder only appears with the game finished and with a winner (it writes into a hidden folder and renames).

What training reads (`scripts/train_gen1_npz.py`): only the tensors and, from `meta.json`, `format`, the two digests, `winner` and the counts. It does not read the move list or check the game's identity. The value target comes from `red` plus the winner; the extra tasks' targets come from the arrays themselves and depend on the order of the rows.

For Rust:
- Writes the same names, types and shapes. Copies the digests from the model's `*_schema.json`.
- Keeps chunks of 64 rows: each chunk weighs the same in a training step, so changing the size would change the rows' weight.
- Keeps the move list. It is what allows redoing the translation and it is the material of the parity check.
- The game's identity (`game`, `game_id`) stays as the Rust generator's own text, with this repository's commit. Nobody checks those fields in training; what the status page requires is **not confirmed**.

In the opposite direction (from training to Rust) a new file per model comes in: the weights in raw format, in the order in which `manifest.json` already lists the name, type and shape of each tensor. A small Python tool in this repository reads `weights.pt` and writes that file; the `ludoroo-ai` branch does not change.

**Done in B6 (09/12).** `bot/src/npz.rs` reads and writes `.npz` and `.npy` (`float32`, `int64`, `bool`; zip with deflate level 6, dates 1980-01-01, `.npy` v1.0 with the header padded to 64 bytes) and `bot/src/record.rs` is the recorder (`GameRecorder`) and the way back (`split_rows`, `rewrite_game`). Proofs (`bot/tests/npz.rs` and `tools/conferencia/bot/conferir_npz.py`), over B0's 9 games with `.npz` (46 chunks, 2,372 rows, 9,094 tensors):
- the bytes of the `.npy` that Rust writes for each of the 9,094 tensors are **equal to numpy's**; the list and order of the entries of the 46 `.npz`s and the `meta.json` (keys, order, values, and the text byte by byte in the 9) are equal to those recorded by Python;
- Python reads the games re-recorded by Rust with `np.load` (keys, order, type, shape and `array_equal`), with `NpzGame` (the 46 chunks, equal to the originals) and runs **one step of `train_gen1_npz`** over them (8 training games and 1 validation game, CPU), exporting the model at the end;
- the recorder's memory cap: at most 63 rows held per head (the 64th becomes a chunk), each row with a cap of 1 MiB (a 3v3 weighs ~230 KB), a row with a non-finite value is refused, the chunk goes out tensor by tensor; the hidden folder is renamed only at the end and deleted if the recorder falls, and a destination folder that already exists is refused.

What the recorder does **not** do yet: create the rows (that is the translation, B4) nor write the Rust generator's own `game` and `game_id` (the caller passes the text; `rewrite_game` copies Python's).

## 6. The interface between the engine and the bot in Rust

### 6.1 What the bot needs from the engine

Checked against the code of `18ab20b` (09/12). "Today" cites file and function; "missing" is only what the bot still asks of the engine, and the slice (M1 to M4, section 8) that delivers it. Blank in "missing": nothing.

| Need | Used by | In Rust today | What is missing |
|---|---|---|---|
| Copy the state | search (1 per decision, 1 per simulation, up to 1 per leaf), rehearsals | `State: Clone` (`src/domain/state.rs:332`); `heroes` in `CowList`, board, positions, waves and minions in `Arc`. Measured in `performance-1`'s `--diag` (`docs/construcao.md`, "Speed benchmark"): `State` of 552 bytes in place, 479 bytes and 4 blocks on the heap, **0.31 µs per copy** (0.21 with the machine free); it was 894 ns and ~32 allocations in version 1 (another measurement, resume point of Arien × Brogan) | nothing (see 6.2) |
| List the options | all | `State::request: Option<Request>` (`engine/mod.rs:193`): type, player, `options: Vec<Sel>`, `can_skip`. **The raw order is already checked:** at every `input` decision the rules recorder keeps the `InputRequest.to_dict()` and `Contract::request` (`tests/trace.rs:615-627`, strict on the ready heroes) compares `wire::request_json` with it by `Value` equality, in which the array's order counts; the planning hand comes in through the raw CRC of the owner's view (`:529-546`) and the upgrade offer through the same `request` (`:783`). Planning: the hand is `State::heroes[h].hand` | **M1: done in B2 (09/12).** `bot/tests/m1.rs` redoes the 22 games of B0 through the driver and compares, at each decision, the recorded options in raw order (`opts`, the planning hand, the `UPGRADE_PHASE` offer) with the ones the engine offers (section 3.7) |
| Request numbers | translation (`REQUEST_NUMBERS` = `attack_value`, `defense_needed`, `minion_modifier`; `OPTION_NUMBERS`: card `defense_value` and `base_defense`, action `value`), rule of thumb (`defense_value`, `type`, `value`), frontend | `Request::context` and `OptionInfo.metadata`, with Python's names, filled in `engine/combat.rs:510-548` (`attack_value`, `defense_needed`, `minion_modifier`) and `:526-541` (`defense_value`, `base_defense`), plus `valid_hexes` and the rest; checked in the request's JSON. They only come out with the "live" game (`Request::live`, `engine/mod.rs:247`, which reads `State::live()`) | **M3: done (09/12, in B3a).** The switch is `Events::numbers` (`State::numbers()`): `Events::on()` turns everything on (the live game), `Events::numbers_only()` only the request numbers (what the rule of thumb uses) and the default turns both off; when off, `option_info` and `context` stay empty. `bot/tests/numbers.rs` redoes a recorded game with the switch off, with only the numbers and on: the numbers-only requests have the live game's numbers (which `tests/trace.rs` already checks against Python), nobody collects events and the moves are the same |
| Apply and advance | all | `phases::commit_card`, `pass_turn`, `finish_planning`, `uncommit_card` (`engine/phases.rs`); `engine::submit_input`, `engine::process_stack` (`engine/mod.rs:447,473`); for the live game, `Session::advance` (`engine/session.rs:1040`) | **B2: done (09/12).** `goa2_bot::play` (`bot/src/driver.rs`) is the "advance to the next decision and say who decides" loop (Python's `continue_game` and `inspect_next_decision`: who owes a card, Emmitt's second card, who answers the request, upgrade) and applies the answer; `tests/random_games.rs::decide` stays as it is |
| Stop before a step | stable frontier, `_play_out`, `_rehearse_defense`, leaf | `engine::process_stack_until(game, st, stop)` (`engine/mod.rs:502`): `stop(&State, &Frame)` is consulted before each step, with the step at the top, and returns `Halt::Stopped` (stopped, the step stays on top), `Halt::Asked` (there is a request) or `Halt::Empty` (the stack emptied). It is Python's `process_stack(stop_before_step=...)` (`goa2/engine/handler.py`; there the stop holds before `should_skip`, here too) | **M2: done in B2 (09/12).** The condition is a generic const parameter of `run_stack` (`STOPPING`, like `ANCHORED`): `process_stack` and `process_stack_anchored` instantiate `<_, false>` and pay nothing (benchmark in section 8). **Used in B9** by the hybrid leaf, which plays to the next stable frontier with `process_stack_until` and `Anchor::reached` (`bot/src/search/hybrid.rs`): no change in the engine |
| Events as data | `_play_out` (adds up what happened), server | `GameEvent` with type, author, target, from/to and typed `metadata` (`domain/wire.rs:366`; the types come out of the `EventType` macro, `:308`); `State::emit` only builds the event if `State::live()`; turning on is `st.events = Events::on()`, `State::take_events` delivers; when off the benchmark does not change (+1%, `docs/construcao.md`, "On and off") | **M2:** the same `live` switch turns on events, texts and request numbers; the search bot wants events without texts, or only the `events.seen` mark (which the rehearsal already uses) |
| Engine rehearsal | action menu | `probe::choice_does_something`, `_from`, `_asking` (`engine/probe.rs:14-39`) | |
| Read the card's recipe | rule of thumb (3 points build, 2 read the stack, 6 functions interpret) | `effects::get_steps`, `get_defense_steps`, `get_on_block_steps`, `get_passive_steps`, `finishing_steps_of` (`effects/mod.rs:535-618`) return `Vec<Frame>`; `Step`, `SelectStep` (`engine/steps/selection.rs:156`, `pub` fields: target, output key, filters, mandatoriness), `Filter` and `Bound` (`engine/filters/mod.rs:67,388`) are `pub`, and `Bound::tiles` gives the range | **M4 (a): done (09/12, in B3a).** `probe::resolve_alone(game, st, frame)` resolves a step on a copy and returns the state and what it offered (`Resolved::offered`); `effects::try_get_steps` is `get_steps` without the panic (`None` for a text not ported). The filter's range accessor was not needed: `text.rs` reads `Filter::Range` directly |
| Rule queries | rule of thumb | all `pub`: `rules::can_perform_action` (`:323`), `find_reachable` (`:726`), `safe_zones_for_fast_travel` (`:434`), `fast_travel_has_safe_zone`, `current_primary`, `current_primary_value`, `current_secondary`, `effective_initiative`, `base_stat`, `computed_stat_card`; `effects::compute_card_stats`; `topology::distance` (`engine/topology.rs:105`); `combat::is_immune_to_actor` (`:261`), `active::is_immune_to_attack` (`:691`); `phases::initiative_is_reversed` (`:259`), `planning_open_for_second_card` (`:153`) | **M4 (b): done (09/12, in B3a).** `Filter::all_pass(filters, game, st, candidate)` says whether a unit passes a step's filters, outside `SelectStep::resolve`; `rules::can_move_with_card` (`can_move` with the card that moves, used by the dodge); `replacement_action` became `pub`; `effects::is_enraged` and `effects::turn_rune_active` are the two hero queries. The distance to the battle zone per map (`heuristic_agent.py:1442`) only serves the hex score (`_battle_zone_distances`, B3's part 2); whether an equivalent table exists is **not confirmed** |
| Hidden information | hidden draw, translation | `phases::uncommit_card` (`:114`) and `Session::uncommit_card` (`session.rs:776`); turned cards in the state; for the frontend, `visibility::card_visible_to` (`domain/visibility.rs:82`) and `view::hero_view`/`card_view` (JSON) | **Came in B3a (09/12):** `HeroState::revealed`, the cards revealed in public (at the reveal, at the discard and at the guess; only written with `Game::tracks_reveals`, which `goa2_bot::create` turns on and the engine and the server leave off), and `bot/src/knowledge.rs` (`public_loadouts`: the decks that the public sustains for a hero, from the level and item hypotheses and the revealed cards), which the dodge risk reads. **Came in B7 (09/12):** `goa2_bot::determinize` (`bot/src/determinize.rs`; uses the engine's `uncommit_card` and `commit_card` and the hypotheses of `knowledge::hypotheses`, with the `Items` ladder of items) and the rule "what hero X sees" **is a single one**: `visibility::card_visible_to` (the one that filters the server's events; `determinize` uses it to know what is the perspective's secret), now with the second card (`extra`) as in Python. The translation (B4) reads the hero's view built in `view.rs` (JSON); B7's test checks that, where the draw leaves the table as it was, that view is the same before and after. `upgrade_reveal` and the `CARD_REVEALED` and `GUESSED_CARD_REVEALED` events (`domain/wire.rs:345`) stay as they were |
| Top of the stack | search, stable frontier | `State::stack: Vec<Frame>` `pub`; `Frame { base, step }`, `Step` is an enum, `Frame::should_skip(&ctx)` says whether it would be skipped; `st.request.is_some()` says whether it awaits an answer | |
| No panic | generation and live game | `not_ported!` is still `panic!` (`engine/mod.rs:38`, 33 occurrences in `src/`), and `effects::hero_is_ready` only lets heroes play in which no path reaches it; the server isolates each command with `catch_unwind` (`server/src/live/bot_side.rs:381`, `rest_side.rs:236`) | `run_stack` has `assert!(count <= 1000)` ("infinite loop") and `expect("asked with no request")`: turn into an error. The generator (B10) needs its own isolation per game |

Ticket 07 asked whether the recipe would stay readable. In Rust's current form it does: an effect is a function that builds the list of steps with the filters inside (`src/effects/arien.rs`).

What the rule of thumb does in Python and changes shape in Rust:
- It writes to the live state and undoes it (`current_actor_id`, `heuristic_agent.py:447`, `:1573`) and resolves selection steps on the live state with a scratch context (`:1692`). In Rust, with a copy of 1 microsecond, it does it on the copy.
- It recognizes situations by text: three request phrases, step class names, metadata keys. In Rust they become types.
- Fixed lists of cards by id (`_PIECE_CARDS`, `_ENEMY_CONDITION_SKILLS` with 22 cards, the opening cards) and two hero queries (`is_enraged`, `active_runes`). They are ported together with the hero: "ready hero" now includes their part in the rule of thumb.
- Caches without a cap: distances to the battle zone per map (`:1442`) and the three per effect id (`:1475`). In Rust, tables computed once per map and per card, of fixed size.
- The search detects a loop by serializing the state to JSON (`engine.py:369`). **Done in B8:** a two-level numeric summary (a cheap one, with phase, round, stack, positions, hands and request, and a full one, the state's `Debug` passed through a hash, only when the cheap one repeats), no JSON. On detection, Python raises `SearchProgressionError` (or `SearchAdvanceLimitExceeded`) and the error **brings down the decision and the generator's game**, with no fallback move; Rust returns `Err` from `Search::run` and whoever calls decides (detail in `docs/construcao.md`, "What B8 delivered").

### 6.2 What this asks of performance

- **Copy.** A simulation makes ~41 copies; at 894 ns that was ~37 microseconds (at today's 310 ns, ~13), against 0.30 s for the whole simulation in Python. Today's copy is no longer the bottleneck. The flat, allocation-free state (ticket 03) becomes an optimization with a number before and after, not a prerequisite.
- **Bot benchmark.** Random games per second are in section 3.7 (B2, `bot/examples/regua_bot.rs` against `tools/conferencia/bot/regua.py --grupo aleatorio`) and so are the rule of thumb's planning decisions per second (B3a, `guided.rs planning_ruler` against `regua.py --grupo planejamento`). The rule of thumb's games per second are also in section 3.7 (B3, `bot/examples/regua_bot.rs --regra` against `regua.py --grupo regra`). Missing, with B8: 2-round simulations per second, against Python on the same core, with the same moves.
- **Threads.** `Game` (what does not change) is shared by reference; each thread has its own `State`, its own network scratch and its own draw generator. The network weights are read-only. In the generation, a thread plays one game at a time; on the server, the threads of a decision add up the visits at the end, as `root_parallel` does today with processes.
- **The network at a single point.** The leaf calls a function that receives the translated position and returns the score. It is the only place that would change for batches on the graphics card. Do not build the batch evaluator now.
- **Memory.** The generation keeps up to 64 rows per type before writing the chunk: ~14 MB per type in Python, per game in progress. With 16 threads that is hundreds of MB, acceptable on the PC and the Mac. On the Pi there is no recording.

## 7. Decisions for Jonathan

**Decided on 07/12/2026: Jonathan accepted the 7 recommendations below ("ok for all").**

**1. The translation for the network (ticket 05): the same as today or a new one?**
I recommend **the same, bit by bit**. The h3-b and its successors work directly, the games already recorded stay valid and it can be checked against Python. The alternative is to design a new translation: it restarts the lineage with training from scratch and loses the judge. When training asks for a new table (v6), it is born in Python and Rust copies it.

**2. How the network runs in Rust.**
I recommend **writing the arithmetic by hand** (option A of section 4.2): it is like redoing in Rust the same spreadsheet of calculations that PyTorch does, reading the same weights. It does not touch the Python model, installs nothing and serves on the three machines. The cost: every time the network's architecture changes in Python, someone repeats the change in Rust, and the test warns if they forget. The alternative is a ready-made network engine (`tract` or `ort`), which requires the fix in the Python model and new packages, with performance still unknown on our network. With option A, ticket 05's question about who fixes the model is left without an owner for now: nobody needs to.

**3. The bot's draw: equal to Python's or a new one?**
I recommend **equal to Python's**: the same generator and the same order of draws. It is what allows requiring "same moves" from the rule of thumb and the search, as is already required of the engine. The cost is the rule "do not change the order of the draws" while Python is the judge. The alternative (ticket 03's new generator, `rand_pcg`) only allows a parity check by statistics, which takes longer to flag a defect; the blind network and the search that ignored the network spent days like that.

**4. The step 2 search today barely decides.**
With 9 simulations and the lock asking for 8 visits on each option, the move is always the rule of thumb's favorite; the search only breaks ties. In more than half of the measured decisions the favorite was unique and the simulations were of no use, at ~2.8 s per decision. Two ways out, which do not exclude each other:
- **In Rust:** port the search and the lock as they are, with the number of simulations as a parameter. I recommend it. Parity comes first, and the question "how many simulations" becomes much cheaper to answer afterwards.
- **In Python, now:** either skip the search when the favorite is unique (the same moves in distribution, close to half the time), or raise the simulations to 16 or more, so the lock can act (slower in the same proportion). I recommend the first if step 2 stays as it is, but that belongs to the bot's roadmap and to whoever takes care of `ludoroo-ai`, with the usual measurement before and after.

**5. What goes into the first port.**
I recommend **only the production path**: rule of thumb, hybrid search with the lock, reference bot (material score), translation, network and recording. Left for when they are used: the network-guided search, the step 3 teacher and the old pipeline. The alternative is to port everything in `src/automata`, which triples the work with code that does not run today.

**6. What runs on the Pi.**
I recommend **the server and the live bots, with a cap of 200 MB for the process**, and no generation. If the Pi is only for hosting games between people, the cap can be lower and the network does not even load.

**7. Graphics card in the generation.**
I recommend **postponing with a measured trigger**: when the generation is in Rust, if the network passes half of the time and the hand-written arithmetic is already optimized, open the stage of the batch evaluator on the card. It will then require option C and the fix to the model. Before that there is no way to know whether it pays off.

## 8. Plan in slices

Each slice has a parity-check test that says when it is done. **Since 08/12 the 32 heroes are in the engine** (Cordelia, beta, is left out; `effects::hero_is_ready`), with maps, lanes, requests, events and the per-player view checked game by game; so the bot's parity-check material already covers 1v1, 2v2 and 3v3 with any hero, and the production generator can switch to Rust as soon as the bot is ready (B10). The size of each item is my **estimate** from what the code has today, in days of one dev (D); the "today" cites file and function from section 6.1.

### Engine slices (they block the bot)

| Slice | Delivery | Today in the engine | What is missing (size) | Done when |
|---|---|---|---|---|
| M1 | options in the same order as Python | **Done by the contract** (`Request::options` is "in Python's order", `engine/mod.rs:198`; `Contract::request`, `tests/trace.rs:615`, compares `request_json` with the recorded `to_dict()`, array by array, at every `input` decision of `tests/fixtures/traces`; the planning hand goes through the view's raw CRC) **and by the driver** (`bot/tests/m1.rs`) | nothing | **Done (09/12, in B2):** the test redoes the 22 games of B0 and compares, at each decision, the recorded options in raw order, the hand and the `UPGRADE_PHASE` offer (3,733 decisions; section 3.7) |
| M2 | stop before a step; events as data, switchable off | **Stop: done (09/12, in B2).** `engine::process_stack_until` (`engine/mod.rs:502`) with the condition as a generic const parameter of `run_stack` (`STOPPING`, next to `ANCHORED`). **Events done:** typed `GameEvent` (`domain/wire.rs:366`), `Events::on()`, `State::take_events`, off at no cost (`docs/construcao.md`, "On and off") | **Left for M3:** separate "collect events" from "build texts" so the bot's `_play_out` can want the events without paying for the text (0.5 D); goes together with the request-numbers switch | **Done (09/12):** `bot/tests/stop.rs` (stopping before a chosen step and continuing gives the same game, at each decision of 15 games) and the engine benchmark equal with the condition off: alternating the `origin/main` binary and the new one on cpu 5 (8 s per pass, 3 rounds of each, each pass measured by `examples/regua.rs`), the median of the medians is **887,346 against 890,666 decisions/s** on the usual benchmark (best pass 912,769 against 924,246) and, on `--mesa`, **524,783 against 518,597** in 3 rounds (the "before" has 2.3% variation by itself between rounds) and **526,075 against 527,013** in another 6 (best pass 537,122 against 543,350; one "after" pass was disturbed, 456,419). A first alternation, with the machine more loaded, gave medians of 865,215 against 875,656 and 511,349 against 476,033 (with disturbed passes on both sides) and best passes of 905,379 against 914,676 and 533,380 against 535,290: no difference beyond the noise |
| M3 | request with the numbers that Python sends along | `Request::context` and `OptionInfo` (`engine/mod.rs:207-210`), with Python's names (`attack_value`, `defense_needed`, `minion_modifier`, `defense_value`, `base_defense`...), filled in `engine/combat.rs:510-548` and checked in the JSON; **only with `State::live()`** (the same switch as the events): when off `option_info` and `context` stay empty | a switch of its own (suggested name: an `Events` sibling, `State::numbers`) to turn the numbers on without turning on events or texts, and to measure the benchmark with it on (the search runs "off the air" and the bot needs the numbers); confirm with B0 that the numbers of `REQUEST_NUMBERS`/`OPTION_NUMBERS` match decision by decision, including the defense and action requests with `OptionInfo` of at most 2 metadata (1 D) | **Done (09/12, in B3a):** the `Events::numbers` switch and `bot/tests/numbers.rs` (section 6.1). Engine benchmark equal with the switch off (section 3.7) |
| M4 | public queries for the bot (section 6.1) and `uncommit_card` | `phases::uncommit_card` (`engine/phases.rs:114`) and `Session::uncommit_card` (`session.rs:776`); the rule queries are `pub` (`rules::can_perform_action`, `find_reachable`, `safe_zones_for_fast_travel`, `current_primary`..., `effects::compute_card_stats`, `topology::distance`, `combat::is_immune_to_actor`, `active::is_immune_to_attack`); `effects::get_steps` and the types `Step`, `SelectStep`, `Filter`, `Bound` are `pub` | (a) resolve an isolated step on a copy and return what it offered (`probe.rs` already does the core: 1 D); (b) "this unit is a valid target of this step", today only inside `SelectStep::resolve` (1 to 2 D); (c) public knowledge of the cards (`card_knowledge`: hand hypotheses, cards revealed forever) and the hidden draw: **does not exist in Rust**, it is B7 (3 to 5 D); (d) the distance to the battle zone per map: **not confirmed** whether it already exists | used by slice B3 with no access to a private field. **Came in B3a (09/12):** (a) `probe::resolve_alone`, (b) `Filter::all_pass` and the rule and hero queries (6.1), and of (c) what the dodge risk asks for: the record of the revealed cards and the decks that the public sustains (`bot/src/knowledge.rs`). **The hidden draw came in B7 (09/12).** **Still open:** (d), which only B3's part 2 asks for |

M1 to M3 also serve the server (the menu's order, the events and the request numbers go to the frontend). **What changed from version 1 to 2:** M1 stopped being a slice (the contract already compares the raw order); M2 lost the events half; M3 became "separate a switch" instead of "compute the numbers"; M4 stayed with what the bot actually asks for (isolated step, valid target, hidden) and lost `uncommit_card`, which already exists. M4's parts (a) and (b) and M3 came in B3a (09/12); **M1, M2, M3, B2 and B3 are done** (B3 in two deliveries, B3a and B3b, 09/12).

### Bot slices

| Slice | Delivery | Depends on | Done when |
|---|---|---|---|
| B0 | Python recorders: rule-of-thumb games with scores and draws; hybrid games with a tree per decision and leaf scores; network inputs and outputs | nothing | **Done (09/12):** 1v1, 2v2 and 3v3 material with the 32 heroes in `tests/fixtures/bot/` (10 MB, section 3.7), reproducible by `tools/conferencia/bot/regravar_bot.sh`, and the Python benchmark |
| B1 | complete Python draw: 256-bit seed, `random`, `choice`, `sample`, `getrandbits` | nothing | **Done (09/12).** `PyRandom` in `src/py.rs` seeds by an integer of any size (256 bits and more), text and bytes, and does `getrandbits(k)` for any k, `randrange`, `randint`, `choice`, `shuffle`, `sample`, `choices` with and without weights, `uniform`, `randbytes` and `words_drawn()` (the position, in 32-bit words); 10,880 mixed calls of 37 seeds match the table `tests/fixtures/bot/sorteios.json` recorded by CPython 3.14 |
| B2 | game loop, driver and random bot | M1, B1 | **Done (09/12):** crate `bot/` (package `goa2-bot`, only depends on the engine), `Agent`, `play`, `RandomBot`; Python's 9 random games (19,447 moves) come out equal from the seed alone, and **480 times more games per second** (193 against 0.40 on one core, 9.1 MB peak; section 3.7) |
| B3 | rule of thumb, in four parts: (a) card score and reading of the recipe, (b) option score per request type, (c) rehearsals, (d) upgrade | M1 to M4, B0, B1, B2 | guided mode and then loose mode (3.2); benchmark of rule-of-thumb games per second. **Part (a) done (09/12, B3a):** `Thumb::choose_planning`, `score_card`, `card_actions` and everything they call (the text reading, the aiming rules, Reload! and the spell schools, the enemy-condition skills, the dodge risk, the fixed lists by id), in `bot/src/{thumb,text,dodge,knowledge}.rs`; the guided mode checks in each of the 629 rule-of-thumb planning decisions the scores (64 bits), the card, the generator and the text readings, plus those of the live server's agent (`exact_cards`), the hero queries and the search's priors with the material score (section 3.7); the planning does 13 µs per decision, ~280 times Python (~240 against its best pass). **Parts (b), (c) and (d) done (09/12, B3b):** `Thumb::choose_input`, `score_option` and everything they call, for the engine's 13 request types, in `bot/src/answer.rs`; the rehearsals (`_option_trials`/`_play_out`, `_rehearsed_defense`, `_piece_choice_score`, `_upgrade_trial`) in `bot/src/rehearse.rs`, on a copy of the state, with the events as data; `_choose_upgrade`; `Thumb::pick_closes_the_text`. **Guided mode** at each request decision of the 16 recorded games (3,136 decisions, 13 request types): the 19,100 option scores in the 64 bits, the answers, the generator's position before and after, the defense rehearsals and the upgrade scores; **loose mode**: the 16 games from the seed alone, 3,957 moves equal to Python's, 4 to victory; **23.3 games per second against 0.033** (709×) on one core, 13.3 MB peak against 902 MB (section 3.7). Without inheriting anything more: B8 uses `Thumb` as it is (`score_hand` for the prior, `choose_input` inside the simulations with `Config::production()`) |
| B4 | translation: (a) numbers from the JSON schema and text hash, (b) player view and graph, (c) the decision's candidates | (a) nothing; (b) and (c) M1, M3, B0 | tensors identical to the recorded rows. **Done (09/12):** `bot/src/tensor/`, `tests/tensor.rs` and `tests/traducao.rs`; 9 games, 2,372 rows (1,440 move and 932 value) and 467,452 tensors equal bit by bit, plus 17 games translated whole without error and with the row count of `meta.json`; **4,346 move translations per second in Rust against 24.6 in Python (177×)**, still with the JSON view, which is half the time and 1,949 of the 2,003 allocations per translation (section 3.7) |
| B5 | network: tool that exports the weights, the hand-written arithmetic, measurement on the three machines | B0 | score within 1e-5 of PyTorch; milliseconds per evaluation against today's 24 to 31. **Done (09/12):** `exportar_rede.py` (refuses what it does not know), `bot/src/net/`, `tests/fixtures/rede/` (3.4 MB); the 536 rows match at 8.9e-6 (move, with the scaled tolerance of section 3.4) and 7.7e-7 (value); **1.2 to 1.4 ms per evaluation on the PC (2.0 to 2.4 without AVX2) against 18 to 20 for PyTorch on the same arithmetic** (section 4.5); Mac and Pi: commands ready, **to be measured** |
| B6 | `.npz` and `meta.json` recording | B0 | Rust reads a Python game, records it again, and Python loads identical arrays; a training step runs. **Done (09/12):** `bot/src/{npz,record}.rs`; 9 games, 46 chunks, 9,094 tensors with the `.npy` bytes equal to numpy's, `meta.json` equal byte by byte, `np.load`, `NpzGame` and a step of `train_gen1_npz` over what Rust re-recorded (section 5) |
| B7 | hidden draw and public knowledge of the cards | M4, B0, B1 | same hands drawn as Python, per seed. **Done (09/12):** `bot/src/determinize.rs`; 6,707 recorded calls match (same draw and generator at the same position; section 3.7); **64,770 draws per second against Python's 518 (125×)**, with no memory that grows; the server's `random` uses the `RandomBot`'s choices |
| B8 | search: tree, descent, simulation, round cutoff, lock, material score | B2, B3, B7 | proof 1 of section 3.5. **Done (09/12):** `bot/src/search/`; **proof 1:** the 5 games with the material score, 307 decisions, 1,828 simulations, 2,486 priors, 2,793 options and roots, 614 moves and the team generator's position, **0 differences**; **proof 2 done early** with the recorded leaf: 357 decisions, 1,268 simulations, 0 differences (the stable frontier did not need to be ported; it is B9's); the loop returns an error and Python brings the game down; **the tree has at most simulations + 1 nodes** (design cap 4,097 nodes, 224 KiB), 76 KiB of peak at 32 simulations in 3v3 and nothing grows with the decisions; **262 to 4,165 2-round simulations per second on one core against 1.4 to 10.4 in Python (177× to 467×)**, 1.3 to 8.6 ms per decision with 9 simulations; the rule of thumb (`SELECT_NUMBER` and `SELECT_CARD_OR_PASS`) is 87% of the 2v2 time (section 3.7). The engine did not change |
| B9 | hybrid leaf: stable frontier, value translation and network | B4, B5, B8 | proofs 2 and 3 of section 3.5. **Done (09/12):** `bot/src/search/hybrid.rs` (`HybridLeaf`, `NetValue`) and `bot/src/tensor/direct.rs` (the value read directly from the `State`); **proof 2** with the real stable frontier, copy and leaf rule of thumb (recorded score in place of the network's arithmetic): 357 decisions, 1,268 leaves, **0 differences**, with the leaf generator's words equal in the 1,268; **proof 3** with Rust's network: 357 decisions on Python's path, **0 different moves**, worst leaf 1.0e-6; the value translation went from 221 to 262 µs and 1,990 allocations to **48 to 58 µs and 0 allocations** with the tensors equal bit by bit; network scratch **1.4 to 2.1 MB per thread** from 1x1 to 5x5 and a proposed input cap for the Pi (section 4.4); the benchmark of the search with the network is in section 3.7. The engine did not change |
| B10 | generator: threads, resume, a bad game does not bring it down, memory cap | B3(d), B6, B9 | gate of 30 in 60; games per hour; Python's training reads what Rust generates. **Done (09/12):** `bot/src/generate/` and the `gerar` and `portao` binaries; gate **54/60** (the generator's search) and **52/60** (the `d2_vs_heuristic.py` one); PyTorch training reads the Rust games and trains on them (200 CPU steps, held-out loss drops, see 3.7); **one core does 356 / 973-1,084 / 521-562 games/hour at 1v1 / 2v2 / 3v3, and 4 threads do 2,363 (1v1), 2,840 (2v2), 1,344 (3v3) and **2,110 on the mix production plays (1,500 games)****; memory 42 to 53 MB on one thread and ~40 MB more per thread (174 MB with 4 threads); a long run with no failure (1,500 games on 4 threads: 0 failed, 0 cut, 174 MB peak with no growth, correct resume); **the scope changed on 09/12 (Rust is the reference; the comparison with Python is a record)**: of the 158 Python production games that can be compared, 124 come out identical (104 before the rule of thumb's text notebooks became one table per game, `Memos`), and the 5 Python games generated on purpose, 5 of 5; the stack overflow of the radius aura with the topology was fixed in the engine (section 3.7) |
| B11a | the `SearchBot` and the classic `heuristic` and `ismcts` on the live server (deadline, threads, node cap, the fallbacks to the rule of thumb) | B8, B3 and the server (F13) | whole games of the Rust server equal to Python's, decision by decision, with 1 and 2 workers; 8 games at the same time below the Pi's memory cap. **Done (09/12):** `bot/src/search/bot.rs` (`SearchBot`: `decide_plan`, `decide_answer`, `set_cancel`, `take_warning`, workers in threads up to `MAX_WORKERS` = 16, deadline at 90% and the search that stops at the request), `server/src/{brain,bounded}.rs`; 368 decisions of the recorder (`tests/search_bot.rs`) and, on the server, **4 whole `ismcts` games (258, 178, 380 and 406 search decisions; 1 and 2 workers) and 3 of `heuristic` (361, 318 and 326) with logs equal to Python's, plus the 1x1 and 2x2 sessions with a human, 0 differences outside the list**; a 9-simulation decision in 4 to 6 ms on the Rust server against 1.4 to 1.8 s in Python (≈ 280×), the default 200-simulation search in 58 ms; 8 `ismcts` games at the same time, 2 workers: peak of 32 MB and 35 threads (server and bots); the search's hot path did not get worse with the deadline and the request to stop (ratio 0.989 to 1.008). B10 builds the generator's agent (`_hybrid_agent`: `SearchConfig::production(9)`, `root_prior: None`, the network leaf, `workers: 1`, `timeout: None`) with the same `SearchBot`. Recipe and numbers in `docs/construcao.md` |
| B11b | the hybrid leaf (the h3-b network) in the live server's `ismcts` (`GOA2_HYBRID_VALUE_MODEL`) | B9, B11a | the server decides equal to the crate's `SearchBot` with the hybrid leaf called directly (same position and seed) and whole games of hybrid bots reach the end, with 1 to 8 workers. **Done (09/12), Rust only:** `server/src/model.rs` (loads the `.goa2net` next to the artifact's folder once per process and checks the original artifact's digest; **refuses to start** with a missing artifact or a wrong digest), `bot/src/search/pool.rs` (`NetPool` and `PooledNet`: the `NetValue` lent to each evaluation, memory bounded by the search threads in activity), `Leaf::restart` (each worker's leaf restarts from the seed at each decision, like the one that travels by pickle in Python), `ServerLeaf` in `server/src/brain.rs`; **input cap** 2,048 records and 12,288 edges on by default (the proposal of section 4.4), a position above it falls back to the rule of thumb (`fallback=error`); outside `forgotten_island` + `LONG` + manifest heroes `ismcts` plays with the material leaf. `server/tests/model.rs`: 11 tests and 3 `--ignored`; decision equal to the crate with 1, 2 and 4 workers on the PC and 8 on the Mac; whole bot games: PC 18.7 MB (1 worker) and 21.4 MB (2), 8 at the same time 36.7 MB; Mac 59 MB (2 workers, 8 searches), 63 MB (8 workers, 2 searches) and 168 MB (8 workers, 8 searches); a 200-simulation decision 0.44 s on the PC and 0.29 s on the Mac against 0.08 s for material. The pool costs nothing (ratio 0.988). Recipe (including the conversion of the weights for the deploy) and numbers in `docs/construcao.md` |
| ~~B11c~~ | the immediate edge of the material leaf (`leaf_mode: "immediate"`) | B8, B11a | **cancelled (09/12, Jonathan's decision)**: the bot stopped comparing itself with Python, so the Rust server's 400 (`... asks for leaf_mode 'immediate', which this server does not play yet`) is an intentional difference, like `search.artifact` and `GOA2_COMPACT_VALUE_MODEL` (warning on startup). The frontend does not send `leaf_mode`. If one day the immediate edge is needed, what is left to port is `public_consequence.py` (412 lines), `contextual_noop.py` (100 lines), the root coverage of `engine.py` and the capture of the snapshot at each edge, 900 to 1,200 lines of Rust (estimate) |
| B11 | matchups (deadline, threads, node cap in the generator) | B10 and the server | Rust against Rust matchup reproduces Python's bands; memory peak on the Pi below the cap |
| B12 | the hidden-card draw keeps what the perspective sees, and the server's bots share the game's text notebooks | B7, B10, B11b | a count over the recorded calls (no draw takes a card the perspective sees off the table) and the server deciding like the generator's assembly. **Done (09/12), only in the Rust:** `bot/src/determinize.rs` (see 3.7, the finding on Python's draw), `server/src/{brain,bounded}.rs` and `server/src/live/bot_side.rs` (one `Memos` per game, created on the first decision of a `heuristic` or `ismcts` hero, in `Ctx.memos`); 833 of 4,879 recorded calls changed the table before and 0 after; `oculto-jogos.jsonl.gz` recorded again from the Rust (1,008 calls changed), the rest of the checks against Python stayed equal; the draw costs about 3% more per call (8.3 to 8.6 microseconds), games per hour unchanged within the noise; gate 55/60 and a mirror of 328/600 (54.7%, no conclusion about strength). Rulers: `docs/construcao.md`, "B12 on the benchmark" |
| B13 | batch evaluator on the graphics card (was B12) | decision 7 | only if the trigger fires |

### What goes in parallel

- **Now, without depending on the engine:** nothing more: B0 to B9 have been done since 09/12. B10 (the generator) was done on 09/12.
- **After M1 (B2 done):** B3 and B4(b, c) side by side (done). B3 is the biggest piece (2,275 lines in Python) and split well into two parts: the scores per request type and the rehearsals.
- **Critical path:** (M1, M2, B2 and B3 done) → B8 (done) → B9 (done) → B10. The network (B5) and the recording (B6) were done well before they were needed, and that was on purpose: the network was the piece with the most uncertainty in performance, and it gave 13 to 16 times PyTorch on one core.
- **With each batch of new heroes in the engine:** the hero's part in the rule of thumb and parity-check games with them.

## 9. Styles: the rule of thumb as data (09/12)

**Why.** The bot is trained on games played by itself and measured against the rule of thumb and the
classic search: all mirrors. A bot that is good against itself can be horrible against people, who
farm minions where it hits heroes, push the wave where it levels, or hold back where it rushes.
Jonathan's rule (09/12): nothing is measured only against the rule of thumb. So the way the rule of
thumb plays has to be a choice, not a set of constants.

**What.** Every number that shapes how the rule of thumb plays lives in one `Style`
(`bot/src/style.rs`), passed to `Thumb` (one per hero: `Thumb::with_style`, `with_styles`,
`set_style`). `Style::default()` is today's rule of thumb, to the bit: it is the `brawler` preset and
every recorded-game test (`guided`, `free`, `search`, `search_bot`) runs on it unedited. A knob the
rule of thumb did not have (marked new below) has weight 0 in the default, its term is guarded by
`!= 0.0`, and the default adds nothing. One table (`knobs!` in `style.rs`) holds each knob's name,
default and sampling range; the struct, `Style::default`, `Style::KNOBS` and `Style::sampled` all
come from it, so the code and this table cannot drift apart.

| Knob | Default | Sampled range | What it does |
|---|---|---|---|
| `attack_premium` | 15 | 0 to 20 | An attack with a target in range scores this plus its value (a skill or a move scores 6) |
| `attack_hero_bonus` | 0 (new) | -6 to 6 | Added to that attack when it can hit an enemy hero |
| `attack_minion_bonus` | 0 (new) | -6 to 6 | Added when it can hit an enemy minion |
| `skill_score` | 6 | 3 to 9 | A skill's score |
| `move_far`, `move_near` | 6, 5 | 3 to 9 | A move's score with no enemy within 2 tiles, and with one |
| `minion_walk` | 0 (new) | 0 to 6 | Added to a move when an enemy minion that no enemy hero stands next to is out of reach of a step |
| `keep_defense` | 0 (new) | 0 to 1 | Subtracted from a card per point of defense it has: the best defenders stay in hand |
| `prio_attack`, `prio_skill`, `prio_fast_travel`, `prio_movement` | 5, 4, 3.5, 3 | within 1 | The action menu's priority of each action |
| `live_advance`, `live_keep_attack`, `live_opening`, `live_fast_travel` | 0.5, 0.5, 1.5, 0.5 | 0 to 1.5 (opening 0 to 3) | The hints of the bot that people face (`live_hints`) |
| `hero_target`, `minion_target` | 10, 10 | 6 to 14 | An enemy hero, an enemy minion as a target |
| `battle_bonus` | 2 | 0 to 6 | Added to an enemy unit standing in a battle zone |
| `wave_target` | 0 (new) | 0 to 12 | An enemy minion in a battle zone is worth this divided by the enemy minions left there, if the team has a minion there too: the last one is the push |
| `zone_step` | 10 | 7 to 13 | Points per zone closer to the fight |
| `approach_hero`, `approach_minion` | 1, 1 | 0 to 6 | The pull (up to 1 point inside a zone, times this) of the nearest enemy hero, and of the nearest enemy minion |
| `exposure` | 5 | 0 to 12 | Cost, per enemy hero that still acts this turn and hits the tile, of ending a move there |
| `wave_position` | 0 (new) | 0 to 8 | The pull of the enemy minions in a battle zone, each worth 1 over the enemy minions left there |
| `trial_life` | 1 | 0.5 to 1.5 | A life counter taken from the enemy (or lost), in the trial of an option |
| `trial_gold`, `trial_minion` | 0.1, 0.25 | 0 to 0.4, 0 to 0.6 | A coin won; a minion defeated, times its value |
| `trial_zone_scale` | 20 | 10 to 40 | Points of position that make one life |
| `trial_wave` | 0 (new) | 0 to 0.6 | Per minion of advantage in the battle zones an option leaves behind |

The action menu's `Defense` (2), `Clear` (1), `Hold` and `DefenseSkill` (0) stay fixed: they are
rules (a defense must be answered), not taste.

**Presets** (`Style::preset(name)`; only what differs from the default is listed):

- `brawler`: the default. Fights whenever anything is in range.
- `farmer`: `attack_premium` 4, `attack_hero_bonus` -3, `attack_minion_bonus` 3, `minion_walk` 3,
  `hero_target` 7, `minion_target` 13, `approach_hero` 0.5, `approach_minion` 4, `trial_life` 0.7,
  `trial_gold` 0.3, `trial_minion` 0.5. Walks to a free minion where the brawler hits the hero in
  front of it.
- `pusher`: `attack_minion_bonus` 1.5, `minion_walk` 1.5, `minion_target` 11, `approach_minion` 2,
  `wave_target` 10, `wave_position` 6, `trial_wave` 0.5. The wave counts.
- `cautious`: `exposure` 12, `keep_defense` 0.6. Does not like to be hit.

**Sampled styles.** `Style::sampled(rng)` draws every knob uniformly from its range, in table order,
one draw each. `Style::for_hero(world_seed, hero)` is the style a hero draws in a game: the draw
comes from a generator seeded by the game's seed and the hero's place at the table, so the same game
and hero always draw the same style, whoever asks and in what order. The ranges are the third column
above; they were chosen wide enough that two draws differ in what they do (a style at the top of
`attack_premium` attacks anything in range, one at the bottom prefers a skill or a walk), and narrow
enough that a draw still plays a game (the knobs only rank the options the engine offers, so no
draw can answer illegally; which card defends is not a knob).

**Tests.** `bot/tests/style.rs` has one small scene per new knob where the knob flips the choice, and
`rehearse::tests` one for `trial_wave`. The default's exactness is the existing recorded-game tests.

**Speed.** The same within noise: `regua_bot --regra` (one pinned core, base and new binaries
alternated, 5 runs) 12.9 against 13.2 games/s; `regua_geracao` (h3-b, 9 games 3v3,3v3,2v2, 3 runs)
72.6 s against 73.9 s per 9 games (a spread of 11% between runs of the same binary).

**The league (`league`).** The gate and the 600-game yardstick (`portao`) measure a network against
one opponent that plays one way. `league` puts several styles at the same table and plays every pair
of them on the same seeds with the seats swapped: seed `S` is played twice per pair of styles, once
with the first on red and once with it on blue, so each hero draw is played from both sides. The
heroes come from the seed as in the gate (`random.Random(seed).sample(pool, 2n)`, the first half
red); the map is `forgotten_island`, `LONG`. Memory is counters only: a game's result is added and
dropped.

```bash
cargo build --release -p goa2-bot --bins
# the four presets and four sampled styles, plain rule of thumb, 3v3 and 2v2, +-5 points per cell
./target/release/league --styles brawler,farmer,pusher,cautious,sampled:1,sampled:2,sampled:3,sampled:4 \
    --pairs 192 --format 3v3,2v2 --threads 8
# the same presets inside the classic material search (9 simulations per decision)
./target/release/league --styles brawler,farmer,pusher,cautious --bot classic --pairs 48 --threads 8
```

- `--styles` entrants: a preset name, `sampled:K` (one style drawn from seed `K`, the same in every
  game) or `mixed` (every hero draws its own style from the game seed, `Style::for_hero`).
- `--bot thumb|classic|hybrid`: who plays a side. `thumb` is the plain rule of thumb, one agent
  for the table; `classic` and `hybrid` are one search per team (as in `portao --opponent
  classic` and the production agent), and the team's rules of thumb (the favourite, the
  continuation, the prior, the upgrade) play the style, for every hero of the table: a style assumes
  everybody plays like it. `hybrid` needs `--model`.
- The matrix cell is the row's win rate against the column, with the half width of the 95% Wilson
  interval and the number of decided games; the last column pools a row against all the others.
  192 pairs are 384 games a cell: +-5 points.
- The behaviour table, per style over all its games: the share of the enemy units it picked that
  were minions (attack, push and pull targets); the mean hero level at the start of rounds 3, 5 and
  7; wave pushes per game; rounds per game; and how games ended (a team out of lives, the last wave
  pushed, the throne reached, a special win, no winner by the round cap). The endings are read off
  the final state, and a push that ends the game moves no battle zone, so it is counted for the
  winner.

**First results (09/12, plain rule of thumb, 192 seed pairs a cell, 384 games, the same seeds in every
pair).** Each cell is the row's win rate against the column, with the half width of the 95%
interval, and the games decided. Commit `b6501be` (the styles) plus the league; the command is the
first one above.

`3v3, thumb bot, 192 seeds per pair, first seed 50000, 6.0 min`

```
row beats col         brawler          farmer          pusher        cautious       sampled:1       sampled:2       sampled:3       sampled:4      all others
brawler                 -  65.9±4.7 (384)  59.4±4.9 (384)  49.0±5.0 (384)  70.6±4.5 (384)  52.3±5.0 (384)  59.9±4.9 (384)  70.1±4.6 (384)  61.0±1.8 (2688)
farmer     34.1±4.7 (384)               -  50.8±5.0 (384)  41.1±4.9 (384)  63.3±4.8 (384)  39.8±4.9 (384)  43.5±4.9 (384)  64.1±4.8 (384)  48.1±1.9 (2688)
pusher     40.6±4.9 (384)  49.2±5.0 (384)               -  41.9±4.9 (384)  62.2±4.8 (384)  45.1±5.0 (384)  45.6±5.0 (384)  62.2±4.8 (384)  49.6±1.9 (2688)
cautious   51.0±5.0 (384)  58.9±4.9 (384)  58.1±4.9 (384)               -  67.4±4.7 (384)  59.4±4.9 (384)  55.2±4.9 (384)  62.0±4.8 (384)  58.9±1.9 (2688)
sampled:1  29.4±4.5 (384)  36.7±4.8 (384)  37.8±4.8 (384)  32.6±4.7 (384)               -  30.5±4.6 (384)  35.9±4.8 (384)  39.1±4.9 (384)  34.6±1.8 (2688)
sampled:2  47.7±5.0 (384)  60.2±4.9 (384)  54.9±5.0 (384)  40.6±4.9 (384)  69.5±4.6 (384)               -  52.3±5.0 (384)  64.8±4.8 (384)  55.7±1.9 (2688)
sampled:3  40.1±4.9 (384)  56.5±4.9 (384)  54.4±5.0 (384)  44.8±4.9 (384)  64.1±4.8 (384)  47.7±5.0 (384)               -  62.0±4.8 (384)  52.8±1.9 (2688)
sampled:4  29.9±4.6 (384)  35.9±4.8 (384)  37.8±4.8 (384)  38.0±4.8 (384)  60.9±4.9 (384)  35.2±4.8 (384)  38.0±4.8 (384)               -  39.4±1.8 (2688)
10752 games (0 without a winner, 0 failed); each cell is the row's win rate, 95% interval, decided games

player      games  minions      L3     L5     L7  pushes  rounds      lives  last push     throne      other  no winner
brawler      2688    24.4%    2.68   4.00   5.02    1.12     7.1      85.7%       4.2%      10.0%       0.0%       0.0%
farmer       2688    44.1%    2.76   3.93   5.07    1.74     7.3      62.5%      12.4%      25.2%       0.0%       0.0%
pusher       2688    37.8%    2.73   3.95   5.04    1.63     7.5      70.0%      10.7%      19.3%       0.0%       0.0%
cautious     2688    23.8%    2.60   3.88   4.92    1.06     7.2      82.7%       5.5%      11.8%       0.0%       0.0%
sampled:1    2688    31.1%    2.60   3.67   4.74    1.06     7.5      80.1%       6.5%      13.4%       0.0%       0.0%
sampled:2    2688    28.5%    2.62   3.90   5.00    1.14     7.2      85.1%       5.1%       9.8%       0.0%       0.0%
sampled:3    2688    31.7%    2.71   3.96   5.06    1.31     7.1      82.3%       5.6%      12.1%       0.0%       0.0%
sampled:4    2688    40.1%    2.57   3.66   4.78    1.54     8.2      61.3%      18.2%      20.5%       0.0%       0.0%
```

`2v2, thumb bot, 192 seeds per pair, first seed 50000, 2.9 min`

```
row beats col         brawler          farmer          pusher        cautious       sampled:1       sampled:2       sampled:3       sampled:4      all others
brawler                 -  66.9±4.7 (384)  60.9±4.9 (384)  47.7±5.0 (384)  66.7±4.7 (384)  53.9±5.0 (384)  59.6±4.9 (384)  65.1±4.7 (384)  60.1±1.8 (2688)
farmer     33.1±4.7 (384)               -  49.5±5.0 (384)  41.7±4.9 (384)  60.2±4.9 (384)  41.9±4.9 (384)  43.2±4.9 (384)  63.5±4.8 (384)  47.6±1.9 (2688)
pusher     39.1±4.9 (384)  50.5±5.0 (384)               -  41.9±4.9 (384)  60.7±4.9 (384)  47.9±5.0 (384)  44.3±4.9 (384)  60.7±4.9 (384)  49.3±1.9 (2688)
cautious   52.3±5.0 (384)  58.3±4.9 (384)  58.1±4.9 (384)               -  64.6±4.8 (384)  52.9±5.0 (384)  54.4±5.0 (384)  62.0±4.8 (384)  57.5±1.9 (2688)
sampled:1  33.3±4.7 (384)  39.8±4.9 (384)  39.3±4.9 (384)  35.4±4.8 (384)               -  37.0±4.8 (384)  41.4±4.9 (384)  39.8±4.9 (384)  38.0±1.8 (2688)
sampled:2  46.1±5.0 (384)  58.1±4.9 (384)  52.1±5.0 (384)  47.1±5.0 (384)  63.0±4.8 (384)               -  53.6±5.0 (384)  59.1±4.9 (384)  54.2±1.9 (2688)
sampled:3  40.4±4.9 (384)  56.8±4.9 (384)  55.7±4.9 (384)  45.6±5.0 (384)  58.6±4.9 (384)  46.4±5.0 (384)               -  62.2±4.8 (384)  52.2±1.9 (2688)
sampled:4  34.9±4.7 (384)  36.5±4.8 (384)  39.3±4.9 (384)  38.0±4.8 (384)  60.2±4.9 (384)  40.9±4.9 (384)  37.8±4.8 (384)               -  41.1±1.9 (2688)
10752 games (0 without a winner, 0 failed); each cell is the row's win rate, 95% interval, decided games

player      games  minions      L3     L5     L7  pushes  rounds      lives  last push     throne      other  no winner
brawler      2688    29.8%    2.65   3.84   4.80    1.14     7.9      85.7%       5.6%       8.7%       0.0%       0.0%
farmer       2688    52.2%    2.80   3.95   5.00    1.73     8.3      64.1%      15.2%      20.7%       0.0%       0.0%
pusher       2688    45.9%    2.75   3.91   4.98    1.64     8.4      67.9%      14.1%      17.9%       0.0%       0.0%
cautious     2688    29.7%    2.59   3.73   4.71    1.11     8.2      81.7%       7.7%      10.6%       0.0%       0.0%
sampled:1    2688    36.7%    2.64   3.63   4.62    1.05     8.3      80.8%       7.3%      11.9%       0.0%       0.0%
sampled:2    2688    33.5%    2.63   3.78   4.80    1.13     8.0      83.7%       6.3%      10.0%       0.0%       0.0%
sampled:3    2688    37.4%    2.71   3.86   4.90    1.30     8.1      80.8%       7.8%      11.4%       0.0%       0.0%
sampled:4    2688    47.6%    2.57   3.65   4.70    1.54     9.1      59.6%      20.4%      20.0%       0.0%       0.0%
```

What the numbers say:

- **The default is the strongest of the eight, and the farmer and the pusher are clearly weaker.** The
  brawler (today's rule of thumb) wins 61% (3v3) and 60% (2v2) of its games
  against the others, and beats the farmer 66-67% and the pusher 59-61%. A style that picks minions
  and the wave over heroes loses to the one that fights.
  The cautious preset ties the brawler (51.0 +-5.0 in 3v3, 52.3 +-5.0 in 2v2) and beats the farmer and
  the pusher.
- **The styles differ in how they play, not only in how they score.** The share of the enemy units
  picked that were minions goes from 24% (brawler, cautious) to 44% (farmer) in 3v3 and from 30% to
  52% in 2v2; pushes per game from 1.1 to 1.7; the share of games that ended by the wave reaching the
  throne from 10% to 25%, and by lives from 86% to 62%. The levels hardly move (the mean at the start of
  round 7 is 4.6 to 5.1 for every style).
- **The cautious style looks like the brawler in the table** (same share of minions, same pushes): it
  differs in where it stands and what it keeps in hand, which the counters do not see.
- **The sampled styles span the range** (win rate against the others from 35% to 56% in 3v3, 38% to
  54% in 2v2), so a training game that draws a style per hero gets opponents of every strength, and
  some of them (`sampled:1`, `sampled:4`) lose to every preset.
- A rule-of-thumb game lasts 7 to 8 rounds in 3v3 and 8 to 9 in 2v2; none reached the round cap.

**The same presets inside the classic search (09/12, `--bot classic --pairs 96`, 192 games a cell,
+-7 points).** One material-score search per team with 9 simulations per decision, the team's rules
of thumb playing the style inside it. The thumb runs above are the plain rule of thumb; here the
search chooses the card and the actions and the style only shapes what the search assumes and
continues with. 3v3 took 36.8 minutes on eight threads and 2v2 17.7.

`3v3, classic bot (9 simulations), 96 seeds per pair, first seed 50000, 32.5 min` (run again on 09/12 after the fix of the stall below; the first run, 36.8 min, dropped 4 games and the cells moved by at most 0.3 points)

```
row beats col         brawler          farmer          pusher        cautious      all others
brawler                -  71.4±6.3 (192)  66.1±6.6 (192)  46.9±7.0 (192)  61.5±4.0 (576)
farmer    28.6±6.3 (192)               -  43.8±6.9 (192)  40.1±6.9 (192)  37.5±3.9 (576)
pusher    33.9±6.6 (192)  56.2±6.9 (192)               -  46.4±7.0 (192)  45.5±4.1 (576)
cautious  53.1±7.0 (192)  59.9±6.9 (192)  53.6±7.0 (192)               -  55.6±4.0 (576)
1152 games (0 without a winner, 0 failed); each cell is the row's win rate, 95% interval, decided games

player     games  minions      L3     L5     L7  pushes  rounds      lives  last push     throne      other  no winner
brawler      576    26.1%    2.71   4.14   5.22    0.94     6.5      84.0%       1.9%      14.1%       0.0%       0.0%
farmer       576    47.6%    2.68   3.90   5.10    1.58     7.0      70.3%       8.9%      20.8%       0.0%       0.0%
pusher       576    41.1%    2.70   4.00   5.17    1.53     7.1      72.6%       9.4%      18.1%       0.0%       0.0%
cautious     576    26.8%    2.63   3.98   5.06    0.94     6.7      77.3%       4.5%      18.2%       0.0%       0.0%
```

`2v2, classic bot (9 simulations), 96 seeds per pair, first seed 50000, 17.7 min`

```
row beats col         brawler          farmer          pusher        cautious      all others
brawler                -  68.8±6.5 (192)  66.1±6.6 (192)  53.6±7.0 (192)  62.8±3.9 (576)
farmer    31.2±6.5 (192)               -  49.0±7.0 (192)  46.9±7.0 (192)  42.4±4.0 (576)
pusher    33.9±6.6 (192)  51.0±7.0 (192)               -  47.9±7.0 (192)  44.3±4.0 (576)
cautious  46.4±7.0 (192)  53.1±7.0 (192)  52.1±7.0 (192)               -  50.5±4.1 (576)
1152 games (0 without a winner, 0 failed); each cell is the row's win rate, 95% interval, decided games

player     games  minions      L3     L5     L7  pushes  rounds      lives  last push     throne      other  no winner
brawler      576    32.6%    2.63   3.92   4.96    1.09     7.6      83.3%       4.2%      12.5%       0.0%       0.0%
farmer       576    57.0%    2.73   3.90   5.01    1.67     8.1      61.5%      15.1%      23.4%       0.0%       0.0%
pusher       576    50.4%    2.70   3.95   5.06    1.61     8.2      67.4%      12.2%      20.5%       0.0%       0.0%
cautious     576    33.4%    2.62   3.81   4.93    0.97     7.7      73.6%       5.4%      21.0%       0.0%       0.0%
```

- **The order is the same as with the plain rule of thumb**: the brawler wins 62% of its games
  against the others (3v3: 61.5 +-4.0; 2v2: 62.8 +-3.9), the cautious style 56% and 51%, the pusher
  46% and 44%, the farmer 37% and 42%. The search does not make the styles equal.
- **The search widens the gap of the farmer** (48% against the others with the plain rule of thumb,
  37% with the search in 3v3) and leaves the cautious style close to the brawler (the brawler wins
  46.9 +-7.0 of the games against it in 3v3 and 53.6 +-7.0 in 2v2).
- **The styles still show in the table**: the share of minions among the picks (26%, 48%, 41%, 27%
  in 3v3) and the pushes per game (0.9 to 1.6) are what they were with the plain rule of thumb.
- **4 of the 1,152 games in 3v3 failed, and it was the engine** (`trava-busca`, 09/12). The search's own
  guard fired, `the simulation does not advance (unchanged ACTION_COMPLETE)`: phase `RESOLUTION`, stack
  empty, no request, in rounds 5 to 7 (seeds 50020, 50057 twice and 50094; the 2v2 ran with none). Not the
  styles' plumbing and not the determinized worlds: a state of the real engine that a live game reaches with
  legal choices, where the game would hang. A hero who has not acted yet and loses the card that was to be
  resolved stayed in the list of heroes still to act, and `resolve_next_action` only looked at the heroes that
  have a card, so as the last one he left the stack empty with no request. Two ways took the card: Mrak's
  discard shield (the card in the turn slot is offered as a defense and for a forced discard; seeds 50020 and
  50057, a Mrak and a Whisper at the table: Whisper's Swift Justice makes Mrak perform Rock Solid's movement, which
  retrieves itself and leaves its shield bound to it) and Emmitt's Time Capsule retrieving the turn card (seed
  50094, Gydion's card discarded by a closing step of the last turn, still in the log). The search meets it because
  it tries moves that the rule of thumb does not make (the shield card from the turn slot as a defense, "retrieve
  all" in the Time Capsule): 21,504 games of the plain rule of thumb, with no search, had none. Python hangs the same way (`docs/defeitos-do-python.md`, section 9, and both
  routes reproduced there). The fix is in `resolve_next_action` (the hero leaves the list and his slot is closed, as
  for a defeated hero; `tests/pieces.rs`, `an_unresolved_hero_who_loses_his_turn_card_does_not_stall_the_turn`). The
  four seeds (`league --styles brawler,pusher --bot classic --pairs 1 --first-seed 50020`, and 50057 and 50094
  likewise) now play, and the 3v3 run above, rerun, ended with 0 failed in 1,152 games. Speed of the engine
  unchanged (`regua`, 8 alternating rounds of 8 s on cpu 5, load average 24: cpu-time median 551.2 against 553.5
  thousand decisions/s, before and after).

**The human yardstick (`human_benchmark`).** The league measures bots against bots. Nothing yet
measured them against people, and that is the point of the styles: a bot that wins the league may
still play nothing like the table it will sit at. `human_benchmark` reads recorded games (the
server's replay `.jsonl`, rules version 12; `.jsonl.gz` is read as it is), redoes each one with the
engine's own replay code and, at every decision a person made, rebuilds the state just before it and
asks each bot what it would have picked.

- **Who is the person.** The server marks a decision it made for a bot with `"automatic": true`. A
  hero with at least one `input` record without the flag is a human hero, and all its decisions
  count: the card it committed in planning and its inputs. A hero with none is a bot (or had nothing
  to choose) and is not counted.
- **Agreement.** A decision agrees when the bot picks exactly what the person did. For a tile there
  are two rows: the same zone and the exact tile. The `chance` column is what picking at random among
  the options would agree (the mean of 1 over the options; for the zone row, the share of the options
  that lie in the person's zone; skipping counts as one more option where the request lets the player
  skip). The kinds: the card committed in planning (`plan`), the action on a card (`action`), a unit
  or token picked (`target`), a tile (`hex`), a card inside an effect (`card`), the upgrade
  (`upgrade`) and the rest (`other`).
- **Which bot.** `thumb[:STYLE]`, `classic[:STYLE]` or `hybrid[:STYLE]` (`--model`). A search bot is
  asked as it plays: one search per decision, determinizing what the hero cannot see, so no bot reads
  a hidden card.
- **The behaviour table** has the league's columns and a row for the people: the same requests
  answered by each bot (whom it hits: the share of minions among the units it picks), the levels at
  rounds 3, 5 and 7 of the people's heroes next to the other heroes of the same games, and, with
  `--play N`, the bot's own games (both seats, seeds from `--first-seed`) for the columns that need a
  whole game.
- **Memory.** One replay at a time (its records, its state and one agent per bot) and counters.
- A game that stops halfway (a record the engine does not accept) is counted, its first reason is
  printed, and the others go on. A replay that cannot be read at all is reported on stderr.

```bash
cargo build --release -p goa2-bot --bins
# the seven recorded games in tests/fixtures/replays against the four presets and the classic search
./target/release/human_benchmark tests/fixtures/replays \
    --bot thumb:brawler,thumb:farmer,thumb:pusher,thumb:cautious,classic --iterations 9 --play 20
# the production search with the network
./target/release/human_benchmark tests/fixtures/replays --bot hybrid --model tests/fixtures/rede/h3-b.goa2net
```

The seven games are the ones in `tests/fixtures/replays/`. Six replay to the end (one of them with
rewinds and rollbacks). `945212ee020c` (added 09/12) has three people on one team against three
bots; the others have one person each. The seventh, `8ea6a1597695`, stops in round 1, turn 2: after Neb'Kher's `NO`
the engine asks him a number (options `[2]`) where the record goes on to Razzle. It is a recorded
game the Rust engine does not follow (not looked into here), and it is kept as the test that a game
that does not replay is counted and explained, not fatal.

**First results (09/12, six games, one person at the table in each).** 125 plan decisions, 217
actions, 93 targets, 82 tiles; one game stopped in round 1, so it brings only its first decisions.
The intervals are wide (a few hundred decisions): they say where a bot is clearly away from the
people, not who is closer.

```
kind                  n   chance     thumb:brawler      thumb:farmer      thumb:pusher    thumb:cautious           classic
plan (card)         125    36.1%    46.4±8.6 (125)    48.8±8.6 (125)    48.0±8.6 (125)    52.0±8.6 (125)    42.4±8.5 (125)
action              217    60.2%    89.4±4.1 (217)    89.4±4.1 (217)    89.4±4.1 (217)    89.4±4.1 (217)    90.3±4.0 (217)
target               93    64.3%     67.7±9.3 (93)     64.5±9.5 (93)     64.5±9.5 (93)     67.7±9.3 (93)     68.8±9.3 (93)
hex (zone)           82    57.7%     82.9±8.1 (82)     81.7±8.3 (82)     81.7±8.3 (82)     82.9±8.1 (82)     84.1±7.9 (82)
hex (tile)           82    10.8%    32.9±10.0 (82)    35.4±10.1 (82)    35.4±10.1 (82)    32.9±10.0 (82)     30.5±9.8 (82)
card (effect)        23    57.4%    91.3±12.2 (23)    91.3±12.2 (23)    91.3±12.2 (23)    91.3±12.2 (23)    95.7±10.1 (23)
upgrade              26    28.5%    15.4±13.7 (26)    34.6±17.2 (26)    26.9±16.2 (26)    19.2±14.7 (26)    19.2±14.7 (26)
other                12    54.9%    75.0±22.2 (12)    75.0±22.2 (12)    75.0±22.2 (12)    75.0±22.2 (12)    83.3±20.1 (12)
6 games; 0 human records unreadable, 1 games stopped early; each cell is the share of the person's decisions the bot would have picked the same way (95% interval)

player                           games  minions      L3     L5     L7  pushes  rounds      lives  last push     throne      other  no winner
human                                5    50.0%    3.20   5.20   7.00    1.60     6.4     100.0%       0.0%       0.0%       0.0%       0.0%
bots in those games                  0        -    2.68   4.12   5.20       -       -          -          -          -          -          -
thumb:brawler (same requests)        0    60.3%       -      -      -       -       -          -          -          -          -          -
thumb:farmer (same requests)         0    66.2%       -      -      -       -       -          -          -          -          -          -
thumb:pusher (same requests)         0    66.2%       -      -      -       -       -          -          -          -          -          -
thumb:cautious (same requests)       0    60.3%       -      -      -       -       -          -          -          -          -          -
classic (same requests)              0    54.4%       -      -      -       -       -          -          -          -          -          -
thumb:brawler (own games)           40    23.2%    2.60   3.88   5.10    1.02     6.8     100.0%       0.0%       0.0%       0.0%       0.0%
thumb:farmer (own games)            40    48.3%    2.83   4.14   5.33    1.82     8.2      60.0%      25.0%      15.0%       0.0%       0.0%
thumb:pusher (own games)            40    42.2%    2.74   4.02   5.20    1.62     8.0      60.0%      20.0%      20.0%       0.0%       0.0%
thumb:cautious (own games)          40    24.5%    2.51   3.85   4.92    1.05     7.0     100.0%       0.0%       0.0%       0.0%       0.0%
classic (own games)                 40    20.8%    2.52   4.00   5.08    1.00     6.5     100.0%       0.0%       0.0%       0.0%       0.0%
```

- **A bot agrees with a person where the options are many, and not where they are few.** The
  card committed in planning: 42% (classic) to 52% (cautious) against 36% by chance; the zone of a
  tile: 82 to 84% against 58%; the exact tile 30 to 35% against 11%; the action 89 to 90% against
  60% (and the same for every preset). The target:
  65 to 69% against 64%, no better than chance: a person picks a hero or a minion on purpose and the
  rule of thumb scores the two the same unless a style tells it otherwise, and no preset
  reproduces the choice. The upgrade (26 decisions): 15% to 35% against 28%, nothing to say.
- **The people pick heroes more than any preset does at the same requests**: 50.0% of the enemy
  units they picked were minions, against 60.3% (brawler, cautious), 66.2% (farmer, pusher) and
  54.4% (classic). Compare the rows "same requests" only with the person's row, not with
  "own games": those are other situations (a bot's own games reach positions that a
  person's games do not).
- **The people level faster than any style does.** The person's hero reached 3.20, 5.20 and 7.00
  at the start of rounds 3, 5 and 7, the bots of the same games 2.68, 4.12 and 5.20, and the bots in
  their own games 2.5 to 2.8, 3.9 to 4.1 and 4.9 to 5.3 for every preset and the classic search.
  This is five games with one person each, so it is a direction and not a measure; but it is
  the largest gap in the whole table, and the styles do not span it: their levels differ by less than half a level.
  A style that values the experience (the kills and the minions that pay for it) is the first knob to
  look for.
- **No preset is the person.** The cautious style has the best plan agreement (52%) and the classic
  search the worst (42%); within the intervals (+-8.6), nobody can be ranked. The yardstick is
  for the day there are more recorded games: the command takes a folder, and the counters keep nothing
  else.

**With the seventh game (09/12, `945212ee020c`: three people on one team against three `ismcts`
bots, won by the people with the last push in round 4).** 174 plan decisions, 309 actions, 113
targets, 121 tiles; the findings above hold. Plan: 42.5% (classic) to 47.7% (pusher) against 35.7%;
action 89%; zone 78.5 to 80.2% against 56.9%; target 70 to 73% against 65.5% (still close to
chance). The people's minion share is 51.9% against 55.6% (classic) to 66.7% (farmer, pusher) at the
same requests. Levels at rounds 3, 5 and 7: people 3.12, 5.20, 7.00; the bots of the same games
2.64, 4.12, 5.20. In the new game alone the people reached 3.00 at round 3 against 2.33, killed 8
enemy minions against 2, and won every hero fight but one; the bots' Brogan lost three turns to
Throwing Axe with no target in range (a rules defect, being fixed separately).

**The evolution (`evolve`, 10/12).** Jonathan's idea: put the styles in the games at random, hero by
hero, keep the best and adjust them. `evolve` does that with the plain rule of thumb. A population
(the four presets and sampled styles) plays generation after generation; in every game each hero is
dealt a member at random (`Entrant::dealt`), so a table can have one style or six. A member's fitness
is the share of its heroes' games that their team won (an unfinished game is half). The better half
survives; children of two survivors fill the rest, each knob taken from one of them and, three times
in ten, nudged by up to `--mutation` of its range. Every generation the fittest member (the champion)
plays each preset alone on held-out seeds (900000 and up), seats swapped: that is the measure, not
the fitness. The run is the same whatever the threads. `--out` writes `gen-NN.json` and
`champion.json`, and `file:PATH` plays a written style in `league` and `human_benchmark`.

```bash
./target/release/evolve --population 12 --generations 15 --games 2000 --eval-pairs 60 \
    --format 3v3,2v2 --threads 8 --out evolve-1
./target/release/league --styles file:evolve-1/champion.json,brawler --bot classic --pairs 48 --threads 8
./target/release/human_benchmark tests/fixtures/replays --bot thumb:brawler,thumb:file:evolve-1/champion.json --play 20
```

**First run (10/12; 12 styles, 15 generations of 2,000 games, 3v3 and 2v2; 15 minutes on 8 threads):
no progress past the brawler.**

- The champion against the brawler alone, every generation: 41% to 52%, never above it beyond the
  interval (+-6). The last champion: 49% against the brawler, 56% against the farmer, 55% against the
  pusher, 52% against the cautious. A sampled style of generation 0 (`sampled-10`) tied the brawler
  from the start.
- Inside the classic search (9 simulations, 48 seeds, seats swapped, 3v3) the last champion loses to
  the brawler: 40.6% +-9.6 of 96 games.
- On the human yardstick (the seven games), read as a comparison and never as a target (Jonathan,
  10/12: the people are not the best players, so resembling them is not a goal): plan agreement 40.1%
  against 46.9% for the brawler, minions among the targets at the same requests 66.3% against 59.8%
  (people 52.2%), levels in its own games 2.67, 3.87, 4.86 at rounds 3, 5 and 7 against 2.62, 3.90,
  5.03 (people 3.11, 5.00, 7.00).
- It drifted toward attacking more (`attack_premium` 19.3, `attack_hero_bonus` 3.2, `exposure` 2.9).

**Why it did not move.** The fitness is mostly noise: one style is one hero of three, so a style's
edge is diluted, and after 2,000 games the members' fitnesses spread over 0.46 to 0.55 with an error
of about 0.02. The selection then keeps the lucky ones and drops good ones (the brawler fell out in
generation 3). What to try next: a survivor keeps the fitness of the generations it lived through,
more games per generation, and measuring every champion against the earlier ones (does the
population advance or go round in circles?).

## Not confirmed

- The size of Rust's `State` in 3v3 (the counts of pieces and links of B0's positions are in section 4.1).
- Failure of the ONNX exporter proper (only `torch.export` was run) and the performance of `tract` and `ort` on our network.
- `ort` binary for the Pi (Linux aarch64).
- What the status page and the analysis scripts require of `meta.json`.
- Time of the hand-written arithmetic on the M3 Pro Mac and the Pi 4: on the PC it is measured (section 4.5); on the other two machines the commands are ready and the number **was not measured**. What is claimed of them is only that the same code runs; it was not compiled for aarch64 here.
- Speed of the Rust engine on the bot's path: the whole random game was measured in B2 (193 games per second on one core, section 3.7; the engine benchmark in `docs/construcao.md`, "Speed benchmark"), but the rule of thumb (B3), the leaf's translation (B4), the hidden draw (B7), the search with the material score (B8) and the search with the complete hybrid leaf and the network (B9) are measured in Rust (section 3.7). What was not measured is the Mac, the Pi and the whole generator (B10).
- ~~Whether any card effect has a recipe that varies with the state~~ (**found in B10**): Whisper's Crimson Trail opens with one step or another depending on the empty spawn points, and Python's text notebooks (`_PLAIN_TEXT_EFFECTS`) keep what held the first time; B0's 10 games do not go through that. Rust keeps them per game (`Memos`); what depended on the history of a Python process cannot be redone. **B12 (09/12):** the live server's bots share one `Memos` per game too (`server/src/brain.rs` used one table per rule of thumb until then).
- The lock with 9 simulations was measured in 2 rounds of one game; the rule comes from the code.

## How I measured

Temporary scripts, outside git. All with `PYTHONHASHSEED=0`, `PYTHONPATH=<ref>/src`, `taskset -c 4-7,12-15 nice -n 19`, the reference `.venv`'s Python 3.14.10, torch 2.14.0 with 1 thread.

| Measurement | How |
|---|---|
| Real time per piece and the lock's counter | the configuration of `gen1_selfplay_npz --hybrid --iterations 9` with the h3-b, 2v2 game seed 400002, 2 rounds; timers around `ISMCTSStrategy.select`, `_rollout`, `HybridLeaf.evaluate`, `evaluate_stable_value`, `forward_stable_value`, `choose_planning`, `choose_input`, `_choose_upgrade`, `record_boundary` and `determinize`; the lock wrapped to count tied favorites and visits |
| Time per layer | the same game, 1 round, with `cProfile`; own time summed per code folder. Without the profiler, the same round: 153.7 s |
| `State` copy in Rust | a separate program that loads the 368 resume points of the first game of `tests/fixtures/traces/arien-brogan-4-13.jsonl.gz` and copies each one 2,000 times, counting allocations |
| Translation and network stages, sizes, `PYTHONHASHSEED`, `torch.export` | 105 value positions and 145 move positions of a 2v2 rule-of-thumb game; the same game with both hash seeds |
| Upgrade rehearsal and copies | 3v3 rule-of-thumb-only game, seed 400123, with counters |
| Process memory | `ps` on the d2b and server 8018 processes on 07/12, 15:45 |
| 1v1 game through the production generator | `gen1_selfplay_npz --heuristic --formats 1v1 --pool Arien,Brogan --games 1`, seed 990000 |
| Stop before a step (M2, 09/12, version 3) | the engine's `examples/regua.rs` (`--secs 8`, and `--mesa`) compiled from a `git archive` of `origin/main` (the "before") and from the tree with the change (the "after"), the two binaries alternating on cpu 5, 3 rounds of each; `docs/construcao.md`, "Speed benchmark" |
| Planning benchmark (B3a, 09/12, version 4) | `bot/tests/guided.rs planning_ruler` (Rust, cpu 4, 7 passes) and `tools/conferencia/bot/regua.py --grupo planejamento --passadas 3` (Python, cpu 6), the 629 planning decisions of the 12 rule-of-thumb games, with the machine loaded by the generation; details in section 3.7 |
| Whole rule-of-thumb benchmark (B3, 09/12, version 6) | `bot/examples/regua_bot.rs --regra` (Rust, cpu 5, 3 measurements of 15 s) and `tools/conferencia/bot/regua.py --grupo regra` (Python, cpu 6, one pass of the 16 games, `/usr/bin/time -v` for the memory), with the machine loaded; details in section 3.7 |
| Random bot benchmark (B2, 09/12, version 3) | `bot/examples/regua_bot.rs` (Rust, 10 s around the 9 games, cpu 5) and `tools/conferencia/bot/regua.py --grupo aleatorio --passadas 3` (Python, cpu 5), with the machine loaded by the generation; details in section 3.7 |
| Network benchmark (B5, 09/12, version 5) | `bot/examples/regua_rede.rs` (Rust, 3 s per group, cpu 5, alternating the binaries over 5 rounds, the smallest pass average counting) and `tools/conferencia/bot/regua_rede.py` (PyTorch, `torch.set_num_threads(1)`, `torch.inference_mode`, same 536 rows), with the generation running on the other cpus; details in section 4.5 |
| Search benchmark (B8, 09/12, version 9) | `bot/tests/search.rs search_ruler` (Rust, cpu 5, best of 5 passes; the binary compiled beforehand, outside `taskset`) and `tools/conferencia/bot/regua_busca.py --passadas 2` (Python, cpu 6, best of 2), 12 planning positions per table of the games `h-1v1-arien-brogan`, `h-2v2-min-emmitt-dodger-mortimer` and `h-3v3-razzle-min-gydion-nebkher-tali-emmitt`, 9, 16 and 32 simulations, average load of 17; the split of the time by component, with temporary counters inside the search loop (reverted) |
| Benchmark of the search with the hybrid leaf (B9, 09/12, version 10) | `bot/tests/hybrid.rs hybrid_ruler` (Rust, cpu 5, best of 5 passes after a warm-up one; the binary compiled beforehand, outside `taskset`) and `tools/conferencia/bot/regua_hibrida.py --passadas 2` (Python, cpu 6, the h3-b network on one thread, best of 2), the same 12 planning positions per table as the search benchmark, 9 simulations with `skip_settled_roots`; the split of the leaf's time by wrapped functions in Python (`HybridLeaf.evaluate`, `encode_stable_value`, `collate_stable_values`, `forward_stable_value`) and by timers in Rust (translation, network, leaf); the memory by the allocator that counts live bytes, peak and allocations (`bot/tests/hybrid.rs`, the test alone in the file) |
| Generator benchmark (B10, 09/12, version 13) | `bot/src/bin/gerar.rs` (one thread on cpu 5 or four on cpus 4-7, `/usr/bin/time` for the peak, RSS sampled from `/proc/<pid>/status` every 30 s in the long run) and `bot/examples/regua_geracao.rs` (the time split, cpu 6); the M3 Pro Mac with `/usr/bin/time -l`, no `taskset`; Python, `gen1_selfplay_npz --hybrid --workers 1` one process per game on the same seeds, cpus 4-7, with the machine loaded by other sessions; training, `train_gen1_npz --device cpu` on cpus 4, 6 and 7; details in `docs/construcao.md` |
| B0's material and the Python benchmark (09/12, version 2) | `tools/conferencia/bot/regravar_bot.sh` (recorders) and `regua.py` (one process per core, cpus 4 to 7, with the machine loaded by the generation and an average load near 18); details in section 3.7 |
