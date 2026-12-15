# Inventory of the reference engine's functions

Type: research
Status: resolved
Research: branch `research/inventario`, file `docs/pesquisa/inventario-do-motor.md`

## Question

What does the reference engine offer today, who uses each function (live server, bot, scripts, tests) and what is the proposal for each one in Rust: stays the same, changes shape or ceases to exist (with justification)?

The inventory covers:
- rules and phases;
- the step stack (~138 types);
- filters and validation;
- the 580 effects in 34 files;
- the data of the 38 heroes and the maps;
- persistence and sessions;
- replays;
- per-player views and hidden information;
- events for the frontend;
- the card rehearsal used by the rule of thumb;
- draft, statistics, random draws and seeds.

## Answer

Document: [docs/pesquisa/inventario-do-motor.md](../../../docs/pesquisa/inventario-do-motor.md) (research of 07/12/2026, branch `research/inventario`, commit `5d687a9`, on the reference at `dc95744`).

In short:
- **Step-stack interpreter.** A step that needs a choice returns a request and the loop stops. The answer makes the step run again from the start. Rust needs no special pause mechanism.
- **Steps:** 137 types in 11 families. The enum has 139 values: 2 are dead and 1 is an alias. The effects use about 100 of them.
- **Filters and validation:** 53 filters and the validation service, with 1,158 lines.
- **Effects:** 580 effects and 22 spells.
  - 82% are a fixed recipe: they do not read the state when building the steps.
  - No effect defines its own step or filter.
  - The ultimates of Brynn, Ignatia and Mrak live inside the engine.
- **Random draw:** only at game creation (the tie-break coin and the order of the mines), with Python's `random.Random`. The server uses 128-bit seeds.
- **Rule versions:** 12, with about 25 gates in the code. The bot and the generation use only the current version.
- **State copies:** 7 copy paths (deep copy, JSON for undo, pickle, step copy). The code notes 1.4 ms per copy.
- **The rehearsal is an engine rule:** an action with no candidate does not appear in the menu. It depends on a depth kept outside the state (a context variable, `probe.py:28`) and on the signal "did any event come out?". That is, the events are part of the rule.
- **The bot goes deep into the engine:** it reads the type of the step on top of the stack and the cards' recipe (target and range filters). The server, on the other hand, uses a narrow API (create game, session, per-player view, persistence, replay) plus 2 internal accesses.
- **Ceases to exist in Rust:** the registration of steps at import, the automatic copy of nested steps, the rewiring of shared cards and tokens, the cheap-copy tricks and the random ids with their fix-up on every move.

Questions this opened:
- They became tickets: [Hero and map data in Rust](11-dados-dos-herois-e-mapas.md), [Where the order of sets changes the result in Python](12-ordem-dos-conjuntos-no-python.md) and [How live play uses the Rust engine](13-jogo-ao-vivo-usa-o-rust.md).
- They were noted in existing tickets:
  - in 09: Python's saves and the draw at creation;
  - in 07: the rule of thumb reads the cards' recipe;
  - in 08: copy the rehearsal to the letter or fix a cleaner rule.
- It went into the fog: draft and starting position as bot decisions.
