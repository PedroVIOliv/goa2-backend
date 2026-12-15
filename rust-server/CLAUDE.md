# CLAUDE.md

Guards of Atlantis II backend in Rust: replaces the Python backend (`goa2-backend`, production: `upstream/main`, commit `0f9f937`, rules version 11).

## Fundamental rules (Jonathan, 07/12/2026)

**Priorities, in this order:**
1. **Parity:** the Rust backend replaces the Python backend 100%: rules, API, events and per-player views. Exception: the beta hero (`is_playtest=True` in Python; today only Cordelia) is not ported until it is officially released.
   - **Bot and training-game generation (Jonathan, 09/12/2026):** Rust is the reference, with no decision-by-decision comparison against Python. What still holds is the bot-creation API that the frontend uses and the formats that the PyTorch training reads (`.npz` and the network export).
2. **Performance at every stage:** every change is measured before and after.
3. **Stability:** the game must not break.

**Constraints:**
1. Work with the main frontend (`goa2-frontend`, branch `master`): same REST API and WebSocket, same events.
2. Build for Linux and macOS.
3. Follow Rust development standards, not Python's.
4. Zero memory overflow.

**Target machines:**
1. Linux Mint: Ryzen 5700X3D, RTX 5060 Ti 16 GB (x86_64).
2. Raspberry Pi 4 with 1 GB of RAM (aarch64 Linux).
3. MacBook Pro M3 Pro, 18 GB (aarch64 macOS).

## What this means in the code

- **Same rules, Rust code.** Python production (rules version 11) is the judge of the game rules (the parity check compares decision by decision). It is not the model for how to write code, nor the judge of the bot.
- **The bot-only offer filter (Jonathan, 09/12/2026).** The engine always asks production's questions and offers production's options. What only helps the bot (hiding an action or a mode that does nothing, answering NebKher's laugh with YES, ...) lives behind `Game::offer_filter`, a per-seat mask that is off by default and costs nothing when off: `probe::narrows(game, st, hero)`. It is on for every seat in self-play, generation, arena and the benchmarks, and for the bot seats of the live server; never for a human, except that the live server's `GOA2_HUMAN_OFFER_FILTER` (Jonathan, 15/12/2026: optional, off by default) marks the options it would hide for the human seats instead of hiding them (`Game::human_offer_filter`, `probe::marks`: a human keeps production's whole list and `Request::disabled` records each dead option with a reason, `NO_VALID_TARGET`, `NO_EFFECT`, `NO_SAFE_DESTINATION` or `NOTHING_TO_REPEAT`, sent as `disabled_options` on the wire; the bot-only answers such as the laugh's YES and `forced` stay the bots', `probe::bot_only`). The marks never depend on cards the seat cannot see (`probe::marking`). A question the filter narrows to a single option is `Request::forced` and the bot side answers it without search (`"automatic": true` in the log); answers are always accepted, whatever was offered. A new rule that narrows an offer goes behind `narrows`, never into the rules.
- **Rust standards:** `cargo fmt` and `cargo clippy` with no warnings. Types instead of text: enum instead of string, numeric ids. An input error becomes a `Result`, not a `panic`. No `unwrap` on data that comes from outside.
- **Stability:** no `panic` reachable in a live game. `not_ported!` marks only what is still to be ported; once a hero is complete, no path of theirs reaches it. The server isolates each game: an error in one game does not bring down the others.
- **Memory:** everything bounded and predictable. No growth without a cap (histories, caches, search trees). The smaller target has 1 GB for the whole system.
- **Rewind and other frontend-only features:** the frontend uses rewind (going back in a game), training does not. Everything that only the live game needs (history for rewind and whatever else comes up) is an on/off option per game, and when off it costs nothing: neither memory nor time.
- **Performance:** the speed benchmark is in `docs/construcao.md`. A change on the hot path comes with the number before and after.

## How to work

- Progress, the parity check, conventions and pitfalls are in `docs/construcao.md`. The decision map is in `.scratch/motor-rust/map.md`.
- Python reference (the judge of the rules): production, `/var/www/html/goa2/goa2-backend.wt/production` (commit `0f9f937`, rules version 11). Read only. The fork (`/var/www/html/goa2/goa2-backend.wt/ludoroo-ai`, `ludoroo-ai`) is no longer the rules reference: it only lends its `.venv/bin/python` and its bot code (`automata`) to the recorders. Recording a game on production's rules needs a hybrid tree (production's `goa2` plus the fork's seams): build it with `tools/conferencia/build_production_tree.py` (branch `training`) and pass it to the recorders as `--ref`, with `PYTHONHASHSEED=0`.
- **No Python on `main` (Jonathan, 10/12).** The Python tools (recorders, parity checks, server probes, the network converter) live on the `training` branch, and every change to them goes there. Never merge `training` into `main`; bring recorded fixtures over with `git checkout training -- <paths>`.
- On the work PC, cpus 0-3,8-11 belong to the bot's game generation. Every build, test and measurement runs with `taskset -c 4-7,12-15 nice -n 19`.
- Rust lives in `~/.cargo/bin`: use `PATH=$HOME/.cargo/bin:$PATH`.
- Git: no Claude attribution in commits, PRs or issues. **One branch for finished work, `training` (Jonathan, 10/12):** bot training, the Python tools, experiments, notes and research docs go there freely. **`main` takes only game improvements (engine, server, rules, fixes), and only through a pull request opened after asking Jonathan**; never push to `main` directly. Cut that pull request's branch from `main` with only the game change, never from `training` (which carries `tools/`). No branch stays open unless its work is in development: when it is done, merge it into `training` and delete it, locally and on the remote.
- Language (Jonathan, 09/12/2026): everything that stays in the repo is in English, including names, comments, documentation, program messages and commits. Conversation and reports to Jonathan stay in Portuguese.
