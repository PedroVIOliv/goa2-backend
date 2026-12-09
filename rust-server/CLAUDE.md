# CLAUDE.md

Guards of Atlantis II backend in Rust: replaces the Python backend (`goa2-backend`, branch `ludoroo-ai`).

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

- **Same rules, Rust code.** Python is the judge of the game rules (the parity check compares decision by decision). It is not the model for how to write code, nor the judge of the bot.
- **Rust standards:** `cargo fmt` and `cargo clippy` with no warnings. Types instead of text: enum instead of string, numeric ids. An input error becomes a `Result`, not a `panic`. No `unwrap` on data that comes from outside.
- **Stability:** no `panic` reachable in a live game. `not_ported!` marks only what is still to be ported; once a hero is complete, no path of theirs reaches it. The server isolates each game: an error in one game does not bring down the others.
- **Memory:** everything bounded and predictable. No growth without a cap (histories, caches, search trees). The smaller target has 1 GB for the whole system.
- **Rewind and other frontend-only features:** the frontend uses rewind (going back in a game), training does not. Everything that only the live game needs (history for rewind and whatever else comes up) is an on/off option per game, and when off it costs nothing: neither memory nor time.
- **Performance:** the speed benchmark is in `docs/construcao.md`. A change on the hot path comes with the number before and after.

## How to work

- Progress, the parity check, conventions and pitfalls are in `docs/construcao.md`. The decision map is in `.scratch/motor-rust/map.md`.
- Python reference: `/var/www/html/goa2/goa2-backend.wt/ludoroo-ai` (commit dc95744). Use `.venv/bin/python`, with `PYTHONPATH=<ref>/src` and `PYTHONHASHSEED=0`.
- On the work PC, cpus 0-3,8-11 belong to the bot's game generation. Every build, test and measurement runs with `taskset -c 4-7,12-15 nice -n 19`.
- Rust lives in `~/.cargo/bin`: use `PATH=$HOME/.cargo/bin:$PATH`.
- Git: no Claude attribution in commits, PRs or issues. Push to `origin`.
- Language (Jonathan, 09/12/2026): everything that stays in the repo is in English, including names, comments, documentation, program messages and commits. Conversation and reports to Jonathan stay in Portuguese.
