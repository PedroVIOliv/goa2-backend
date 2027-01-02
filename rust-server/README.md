# rust-server

The Guards of Atlantis II backend in Rust. It replaces the Python backend of this repository: the same
rules, the same REST and WebSocket API, the same events and per-player views, so the `goa2-frontend`
(`master`) plays against it unchanged. It also holds the bots and the training-game generator. Until
14/12/2026 it was its own repository, `jonathangoncalves/goa2-backend-rust`; its history came along.

## Status (09/12/2026)

| Part | State |
|---|---|
| Rules engine, 32 heroes (Cordelia, still in beta, is left out) | Done. Checked decision by decision against the Python engine |
| Server: REST, WebSocket, draft, undo, rewind, clock, replays, share links, bug reports | Done. Checked against the Python server, and played from the real frontend |
| Bots on the server: `random`, `heuristic`, `ismcts`, `ismcts` with the trained network | Done |
| Training-game generator (`gerar`), network checks (`portao`), the style league (`league`) and the human yardstick (`human_benchmark`) | Done |
| Linux x86_64 | Built, tested and measured |
| macOS on Apple Silicon | Built, tested and measured (MacBook Pro M3 Pro) |
| Raspberry Pi 4 (Linux aarch64, 1 GB) | **Not tested yet.** The steps below are the plan |

## What you need

- **Rust**, through [rustup](https://rustup.rs). Tested with Rust 1.100.1; edition 2024 needs 1.85 or newer.
- **Nothing else for the server.** Every dependency is pure Rust, with no C library, no OpenSSL and no
  system packages. The game data (heroes, cards, maps) is compiled into the binary, so the binary runs on
  its own.
- **Python, only for the tools, which live on the `training` branch.** `main` has no Python. The
  tools record Python games, compare against the Python engine and convert a trained network (see
  "Bots with the trained network"). The server never needs them. `training` is the one branch for
  finished work that is not a game improvement: the Python tools, bot training, experiments and notes.
  `main` only takes game improvements and fixes, through a pull request cut from `main`. A `tools/...`
  path in a comment or a doc refers to `training`. Never merge `training` into `main`: bring recorded
  fixtures over with `git checkout training -- <paths>`. Merging `main` into `training` is safe (the
  removal of `tools/` from `main` is already merged there).

The release profile uses fat LTO and one codegen unit because it is faster (see `Cargo.toml`). A clean
release build of the server takes about 45 s on a Ryzen 5700X3D. On an M3 Pro, the full check
(build plus tests, from scratch) takes about 6 minutes.

## Linux (x86_64)

```bash
# 1. Rust (once)
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal \
    --component clippy,rustfmt
source "$HOME/.cargo/env"

# 2. Build the server
git clone git@github.com:PedroVIOliv/goa2-backend.git
cd goa2-backend/rust-server
cargo build --release -p goa2-server

# 3. Run it. It listens on 0.0.0.0:8000 and writes games, replays and logs under the current folder.
GOA2_PORT=8008 ./target/release/goa2-server

# 4. Check it
curl -s localhost:8008/heroes | head -c 200
```

To keep it running across reboots, a systemd unit is enough. This is a suggestion and has not been
tried yet:

```ini
# /etc/systemd/system/goa2.service
[Unit]
Description=GoA2 backend (Rust)
After=network.target

[Service]
WorkingDirectory=/srv/goa2          # games, replays and logs are written here
Environment=GOA2_PORT=8008
Environment=GOA2_ADMIN_TOKEN=change-me
ExecStart=/srv/goa2/goa2-server
Restart=on-failure

[Install]
WantedBy=multi-user.target
```

## macOS (Apple Silicon)

```bash
# 1. Rust (once). Xcode command-line tools provide the linker: xcode-select --install
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal \
    --component clippy,rustfmt
source "$HOME/.cargo/env"

# 2. Build and run, the same as on Linux
cargo build --release -p goa2-server
GOA2_PORT=8008 ./target/release/goa2-server
```

For long builds or benchmarks on a laptop, put `caffeinate -i` in front so that the Mac does not
sleep. Intel Macs are untested, but nothing in the code is specific to the processor.

## Raspberry Pi 4 (Linux aarch64, 1 GB RAM) — not tested yet

The server is meant to run on a 1 GB Pi; the memory budget is 200 MB for the whole process. On the
PC, 8 games of bots at once peak at 32 MB without the network and 37 to 63 MB with it. Nobody has run
it on a Pi yet, so treat these steps as the plan.

**Option A, recommended: cross-compile on a Linux PC and copy the binary.** Compiling on the Pi
itself is slow and may run out of memory, because of fat LTO.

```bash
# On the PC (once)
rustup target add aarch64-unknown-linux-gnu
sudo apt install gcc-aarch64-linux-gnu        # only the linker is needed; there is no C code

# Build
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
    cargo build --release -p goa2-server --target aarch64-unknown-linux-gnu

# Copy and run
scp target/aarch64-unknown-linux-gnu/release/goa2-server pi@<pi-address>:/srv/goa2/
ssh pi@<pi-address> 'cd /srv/goa2 && GOA2_PORT=8008 GOA2_WORKER_THREADS=2 ./goa2-server'
```

**Option B: build on the Pi.** Use a 64-bit OS, add swap (at least 2 GB), and trade some speed for
memory while compiling:

```bash
CARGO_PROFILE_RELEASE_LTO=thin CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16 \
    cargo build --release -p goa2-server -j 1
```

Settings for the Pi:

- `GOA2_WORKER_THREADS=2`: fewer async threads.
- Leave `GOA2_BOT_SEARCHES` (2) and `GOA2_SEARCH_WORKERS` (1) at their defaults.
- The network's input cap (`GOA2_HYBRID_MAX_RECORDS` and `GOA2_HYBRID_MAX_EDGES`) is on by default:
  an oversized position falls back to the rule-of-thumb bot instead of using more memory.

What still has to be measured on the Pi: build time, memory per game, and how long a bot decision
takes, with and without the network. The commands are in `docs/pesquisa/bot-no-rust.md` (section 4.4)
and `docs/construcao.md`.

## Playing from the frontend

The frontend (`goa2-frontend`, branch `master`) talks to the backend through its Worker, which proxies
`/api/*` to `BACKEND_ORIGIN` and strips the prefix. Point it at the Rust server:

```bash
# in goa2-frontend/.dev.vars
BACKEND_ORIGIN=http://localhost:8008
```

Then run `npm run dev` in the frontend and open `http://localhost:3000`. As a sanity check,
`curl -s localhost:3000/api/heroes` should list the heroes.

## Configuration

Everything is set through `GOA2_*` environment variables. Names and meanings follow the Python server
where both have the same setting. The ones you are most likely to need:

| Variable | Default | What it does |
|---|---|---|
| `GOA2_HOST`, `GOA2_PORT` | `0.0.0.0`, `8000` | Where the server listens |
| `GOA2_REPLAY` | `1` | Write each game to disk, so that a restart resumes it and its replay can be opened. `0` keeps everything in memory |
| `GOA2_SAVE_DIR`, `GOA2_REPLAY_DIR` | `data/games`, `data/replays` | Where games and replay logs go, relative to the working folder |
| `GOA2_LOG_DIR` | `logs/games` | Per-game text log (capped at 1 MiB per game; `GOA2_TEXT_LOG=0` turns it off) |
| `GOA2_ADMIN_TOKEN` | not set | Enables the admin routes (replay list, reports) behind this token |
| `GOA2_REPLAY_API` | `0` | `1` opens the admin routes without a token. Local use only |
| `GOA2_CORS_ORIGINS` | not set | Allowed origins, only if the frontend is not on the same origin |
| `GOA2_MAX_GAMES` | no limit | Cap on games held in memory |
| `GOA2_GAME_TTL_DAYS`, `GOA2_REPLAY_TTL_DAYS` | `5`, `30` | Age-based cleanup. `0` turns the cleanup off. An invalid value stops the server at startup |
| `GOA2_WORKER_THREADS` | one per core | Async threads (`2` on the Pi) |
| `GOA2_BOT_SEARCHES` | `2` | How many bot searches may run at the same time in the process |
| `GOA2_SEARCH_WORKERS` | `1` | Threads per bot search (up to 16) |
| `GOA2_HYBRID_VALUE_MODEL` | not set | `folder:digest` of the trained network for `ismcts` bots (next section) |
| `GOA2_LOG_LEVEL` | `INFO` | `DEBUG` also logs the time of each bot decision |

The full list, and every intentional difference from the Python server, is in
`docs/pesquisa/servidor-rust.md`. Two of those differences: the server refuses to start if a data folder
cannot be read, and if the trained network is missing or does not match its digest.

## Bots with the trained network

The `ismcts` bot can score positions with a trained network. The live Python server uses the h3-b
network, with 8 search workers. The Rust server cannot read PyTorch's `weights.pt`, so each model is
converted once into a `.goa2net` file, placed **next to** the model folder, not inside it:

```bash
# Once per model, on a machine with the Python training environment (goa2-backend, branch ludoroo-ai),
# from a checkout of this repo's training branch
REF=/path/to/goa2-backend          # the Python checkout with the model under runs/
cd tools/conferencia/bot
CUDA_VISIBLE_DEVICES= PYTHONHASHSEED=0 PYTHONPATH=$REF/src \
    $REF/.venv/bin/python exportar_rede.py --modelo $REF/runs/gen1/h3-b-model \
    --out /srv/goa2/models/h3-b-model.goa2net
cp -r $REF/runs/gen1/h3-b-model /srv/goa2/models/      # manifest and schemas; weights.pt is optional

# Run the server with it
GOA2_HYBRID_VALUE_MODEL=/srv/goa2/models/h3-b-model:e4ddfcb5d856d1d6e83911408033921d6f7c01dc71a6a5971aacfc0b87a86d37 \
GOA2_SEARCH_WORKERS=8 ./goa2-server
```

At startup the server checks the whole chain (manifest, schemas, `.goa2net`, and `weights.pt` if it is
present) against the digest, and refuses to start on any mismatch. The network covers the games it was
trained on: `forgotten_island`, `LONG`, and the heroes in its manifest. Outside those, `ismcts` uses
its plain material leaf.

How fast it decides (200 simulations): 0.44 s on the PC and 0.29 s on the M3 Pro. How much memory 8
games at once use: 37 to 63 MB, and 168 MB in the worst case (8 searches × 8 workers).

## Before you push

```bash
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --release --workspace
```

All three must be clean. The engine crate (`goa2`) must not pull in tokio, axum or hyper; only
`server/` may. Changes to the hot path come with the benchmark before and after:

```bash
cargo run --release --example regua                       # engine, decisions per second
cargo run --release --example regua -- --mesa             # engine, larger tables
cargo run --release -p goa2-bot --example regua_bot       # bot
cargo run --release -p goa2-bot --example regua_rede      # network evaluation
```

How to measure fairly (pinned core, alternating builds) is in `docs/construcao.md`.

## Training games

`gerar` plays bot against bot with the trained network and writes one folder per game. Each folder
holds the `.npz` files and `meta.json` that the PyTorch training reads unchanged. Training itself stays
in PyTorch on the GPU, in the Python repository.

```bash
cargo build --release -p goa2-bot --bins

# Play 6,000 games with the h3-b network, 9 simulations per move, on 8 threads
./target/release/gerar --out runs/d2c --model tests/fixtures/rede/h3-b.goa2net \
    --games 6000 --validation-games 0 --first-seed 420000 --threads 8 \
    --iterations 9 --formats 3v3,3v3,2v2 --pool todos
```

- **Resuming:** run the same command again. A finished game is never played twice.
- **Splitting across machines:** give each machine its own `--first-seed` range, then copy the game
  folders together.
- **Broken games:** a game that errors is written to `falhas.jsonl`, and the run goes on.
- **Speed and memory:** about 2,100 games an hour on 4 threads of a Ryzen 5700X3D, and about 4,500 on
  6 threads of an M3 Pro. Each thread holds about 40 MB.

Two checks of a network come with the generator:

```bash
# Gate: at least 30 wins in 60 games against the plain rule of thumb
./target/release/portao --model tests/fixtures/rede/h3-b.goa2net --pairs 30 --first-seed 50000 \
    --iterations 9 --format 3v3 --threads 3

# Yardstick: 600 games against the classic search, with a 95% interval
./target/release/portao --model tests/fixtures/rede/h3-b.goa2net --pairs 300 --first-seed 50000 \
    --format 3v3 --iterations 9 --threads 4 --opponent classic
```

On the yardstick, h3-b won 315 of 600 games (52.5%, from 48.5% to 56.5%).

Those two measure a network against one opponent that plays one way. The rule of thumb's way of
playing is data (`Style`: presets `brawler`, `farmer`, `pusher`, `cautious`, and sampled ones), and
`league` plays every pair of styles on the same seeds with the seats swapped. It prints a matrix of
win rates with 95% intervals and, per style, how it plays: whom it hits, how fast it levels, how
often it pushes the wave, how games end.

```bash
# League: four presets and four sampled styles, 3v3 and 2v2, plus or minus 5 points per cell
./target/release/league --styles brawler,farmer,pusher,cautious,sampled:1,sampled:2,sampled:3,sampled:4 \
    --pairs 192 --format 3v3,2v2 --threads 8

# The same presets inside the classic search (--bot hybrid --model FILE for the network)
./target/release/league --styles brawler,farmer,pusher,cautious --bot classic --pairs 48 --threads 8
```

`human_benchmark` is the other half: it redoes games that humans played (replays, rules version 11),
and at every decision a human made it asks a bot what it would have picked. It prints the share of
agreement by kind of decision (plan card, action, target, zone and tile, card effect, upgrade) next
to what picking at random would score, and a behaviour table of the humans against the bots.

```bash
# The humans' games against the four presets and the classic search
./target/release/human_benchmark tests/fixtures/replays \
    --bot thumb:brawler,thumb:farmer,thumb:pusher,thumb:cautious,classic --iterations 9
```

The replays and the networks these commands name live in the lab, not in this repo. A replay (`.jsonl.gz`) is read as it is.

### Rules version and old logs

The server plays production's rules, version 13, and a new game's log says so in its header
(`rules_version`). A game keeps the version it was made under (0 to 13). A newer one is refused with a
clean error (`ReplayError::Rules`), and the game it belongs to is not loaded. Logs written by the
earlier build of this server, whose own version 12 (the fork's rules) is not production's, are migrated
once with `migrate_log`, which never writes over its input and puts, where production asks a question
the fork never asked, the answer the fork gave:

```bash
# Work on a copy of the logs: the tool reads them and writes the migrated ones to <out-dir>
cargo run --release --example migrate_log -- <out-dir> <copy>/replays/*.jsonl
# The final state and the event stream of each migrated log match the old log's
cargo run --release --example digest_log -- <out-dir>/*.jsonl
```

What only helps a bot (hiding an action that does nothing, answering NebKher's laugh with YES) is
the bot-only offer filter: off by default, per seat, never on for a human.

## Repository layout

| Path | What is there |
|---|---|
| `src/` | The rules engine (crate `goa2`) |
| `data/` | Heroes, cards, effects and maps, compiled into the binary |
| `server/` | The REST and WebSocket server (crate `goa2-server`) |
| `bot/` | Bots, search, the network, and the `gerar`, `portao`, `league` and `human_benchmark` binaries (crate `goa2-bot`) |
| `tests/` | Engine tests. The tests that need recorded games or a trained network live in the lab (`goa2-backend-rust`, private) |
| `docs/` | Design, progress and decisions. Start with `docs/construcao.md` |
| `CONTEXT.md` | Glossary of game and project terms |
| `CLAUDE.md` | Ground rules for anyone working in the repo |
