# Map: GoA2 engine in Rust

Label: wayfinder:map

## Destination

The **Rust backend** (rules engine, API server and hot part of the bot) **replacing the reference backend in every use**: live play with the main frontend, bots and game generation. It must have every function of the reference engine, except the ones Rust makes unnecessary, each exception justified. The go was decided on 07/12 without a proof of concept; the map carries the construction along with the decisions.

## Notes

- **Fundamental rules (Jonathan, 07/12/2026), in `CLAUDE.md`:** priorities 1. 100% parity with the Python backend, 2. performance at every stage, 3. stability. Constraints: work with the main frontend (`goa2-frontend` `master`), build for Linux and macOS, Rust standards and not Python's, zero memory overflow. Targets: the PC (Ryzen 5700X3D, RTX 5060 Ti 16 GB), a Raspberry Pi 4 with 1 GB and the MacBook Pro M3 Pro 18 GB.
- **The reference engine is the Python of the `ludoroo-ai` branch** (fork `jonathangoncalves/goa2-backend`, local worktree `/var/www/html/goa2/goa2-backend.wt/ludoroo-ai`): the original Python plus our rule differences. Rust copies its rules; on the inside it is free, with a focus on performance. Decision of 07/12/2026.
- **The original Python stays alive.** Pedro keeps writing cards and rules in Python until he decides to switch to Rust. Therefore:
  - the rules parity check is permanent;
  - translating a new card from Python to Rust has to be almost mechanical. Since 07/12 the code follows Rust standards (fundamental rule): the translation stays mechanical, but into Rust blocks.
- **Scope:** the engine, the server (the same REST API and WebSocket as Python, with the same events and per-player views, for the main frontend) and the hot part of the bot (ISMCTS search, rule of thumb, translation of the position for the network). Game generation runs entirely in Rust. Training stays in Python (PyTorch) and talks to Rust through files, with no bridge on every move.
- **The rule differences stay documented** in `docs/diferencas-de-regra.md`: how it is in the original Python and how we did it. Only rule and menu differences go in; structural and speed ones do not.
- **People:**
  - Jonathan decides. He does not know Rust: explain each choice in lay terms.
  - Pedro owns the original Python and will get access to this repository.
- **Machines:**
  - On the work PC, the bot's generation takes cpus 0-3,8-11. Rust builds and benchmarks run on cpus 4-7,12-15, with `taskset -c 4-7,12-15 nice -n 19`.
  - The Mac (M3 Pro, ARM) can be used freely, but is currently generating games.
- **Execution inside the map (07/12):** the engine is built in stages, starting with the skeleton (board, state, step stack, turn flow) with 2 heroes. Each stage is checked against Python and measured by the speed benchmark (see the go/no-go criterion). The decision tickets are resolved when the construction reaches them.
- **Method:** always measure before and after. A strange number = look move by move before going on.
- **Skills:**
  - `/grilling` and `/domain-modeling`, with the glossary in `CONTEXT.md`;
  - `/prototype` and `/research`;
  - Python's card skills (`goa2-card-effects`, `goa2-card-effect-tests`) will be brought over and adapted once the way of writing a card is decided.
- **Git:**
  - push through the alias `git@gitjonathan:jonathangoncalves/goa2-backend-rust.git`;
  - research in `research/<name>` branches;
  - no Claude attribution in commits, PRs or issues.
- **Language:** Portuguese in the documents; code, names and commits in English (superseded on 09/12/2026: everything in the repo is now in English, see `CLAUDE.md`).

## Decisions so far

- [Rule differences between the original Python and the reference](issues/02-diferencas-de-regra.md): 3 rule ones (tie, charges in version 12, NebKher's laughter), 7 menu ones (the rehearsal cuts options that would do nothing) and 2 format ones; documented in `docs/diferencas-de-regra.md`
- [Inventory of the reference engine's functions](issues/01-inventario-do-motor-de-referencia.md): the engine is a step-stack interpreter (137 types, about 100 used by the effects); 580 effects, 82% fixed recipe; random draw only at game creation; the rehearsal and the events are part of the rule; the bot uses the engine's interior and the server a narrow API; details in `docs/pesquisa/inventario-do-motor.md`
- [Rust libraries for the engine and bot parts](issues/03-bibliotecas-rust.md): `ort` or `tract` for the network (the proof of concept decides), bits by hand in `[u64; 4]`, `tinyvec`, standard-library threads, `rand_pcg`, `criterion`, `ndarray-npy`; state in the copy-and-play style; the current network does not export to ONNX without an adjustment
- [Go/no-go criterion](issues/04-criterio-vai-nao-vai.md): go without a proof of concept (Jonathan's decision); what stays is the speed benchmark: random games per second on one core, identical moves, against today's Python on the same PC
- [Translation of the position for the network](issues/05-traducao-para-a-rede.md): the same as today, bit for bit; the network runs with the arithmetic done by hand in Rust; the bot's random draw equal to Python's; first port only of the production path; Pi with server and live bots, no generation
- [How live play uses the Rust engine](issues/13-jogo-ao-vivo-usa-o-rust.md): the server also goes to Rust, with no bridge, the same for the main frontend; what is only for live play (undo, rewind) is on/off per game

## Not yet specified

- Definitive internal design of the state and the step stack: comes out of building the skeleton.
- Interface between the engine and the bot: copy the state, list and apply moves, draw the hidden cards, threads, batches for the network.
- How to follow the changes of the reference engine and the original Python during the port (frozen revision plus update batches? continuous tracking?).
- Port order of the 38 heroes and 580 effects, and the criterion for "hero done".
- Adapt the card skills to Rust.
- Repository structure, CI, build on the PC (x86) and on the Mac (ARM).
- Draft and starting position as bot decisions in Rust ("every choice is strategy"): the engine offers them; when the bot learns to make them is a matter for the bot's roadmap.
- Format of the game files for training (probably the same `.npz` as today).

## Out of scope

- [Proof of concept](issues/06-prova-de-conceito.md): closed without being done; the go was decided without it and the slice became the skeleton of the real engine.
- Training the network in Rust: training stays in PyTorch.
- Switching the live server's engine: Pedro's decision.
- Frontend.
- Beta heroes (`is_playtest=True` in Python; today only Cordelia): only when they are officially released (Jonathan's decision, 07/12/2026).
