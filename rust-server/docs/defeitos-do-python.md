# Python server defects to fix

> Version 6 · 09/12/2026 · defect 9: a hero who has not acted yet and loses his turn card (Mrak's discard shield, Emmitt's Time Capsule) leaves the resolution with nothing to do, no request and an empty stack: the game hangs (found by the league's search, branch `trava-busca`).
>
> Version 5 · 09/12/2026 · defect 8: an upgrade answer with a `card_id` (or `hero_id`) that is not text drops the connection and leaves the game with no step to receive an answer (found in the final sweep).
>
> Version 4 · 08/12/2026 · defects 5 and 6: the WebSocket accepts JSON that is not an object and the connection drops, and draft lobbies never leave memory (found in F10 of the Rust server).
>
> Version 3 · 08/12/2026 · defect 4: `reveal_player` with `args` that is not an object drops the connection (found in F7 of the Rust server).
>
> Version 2 · 08/12/2026 · defect 3: the decision history accepts the token of another game (found in F5 of the Rust server).
>
> Version 1 · 07/12/2026 · first version: invalid link and clock after the rewind, found in the design of the Rust server.

Findings in the Python server during the design of the Rust server (`docs/pesquisa/servidor-rust.md`). Jonathan fixes them in Python (decision of 07/12/2026); Rust is born with the right behavior. Read in `ludoroo-ai` (`f6e69c6`, `src/goa2` equal to `dc95744`); it remains to check whether the original Python's `main` has the same code.

## 1. Invalid game link: the frontend keeps trying to reconnect

**What happens.** With an invalid token, a token of another game, or a game that does not exist, the server calls `websocket.close(code=4001|4003|4004)` **before** `websocket.accept()` (`src/goa2/server/ws.py:904-922`). In Starlette, closing before accepting refuses the handshake with **HTTP 403 with no body**: the code 4001/4003/4004 never reaches the browser (measured with the probe `tools/servidor/gravar_sessao.py`). The same holds for the draft WebSocket (`src/goa2/server/draft_ws.py:81-144`).

**Effect on the frontend.** The frontend treats 4001-4004 as final: it shows "invalid link" and stops (`goa2-frontend` `src/api/socket.ts:3-6`, `src/hooks/useGameSocket.ts:569-572`). Since it receives an ordinary connection failure (code 1006), it enters the reconnection loop. **Not confirmed in a browser:** the conclusion comes from the frontend code and from the server's measured response.

**Likely fix.** `await websocket.accept()` before `close(code=...)` in the three cases, in the game and in the draft. Test: connect with an invalid token and check that the client receives the close with 4001.

**In Rust:** accepts and closes with the right code (decision 3 of the server design).

## 2. A game with a clock is left with no clock after the vote rewind

**What happens.** The rewind redoes the game from the log (`rebuild_session_for_rewind`, called in `src/goa2/server/ws.py:764-771`). The function that builds the new session, `build_session_from_setup`, zeroes the clock on purpose (`src/goa2/server/replay.py:443-448`). The comment says it is so the replay does not show an invented clock. But the live rewind uses the same function, and nothing on the rewind path gives the clock back. Result: the game goes on **with no time control** after the rewind. The tests compare the state without the `clock` (`tests/server/test_override_replay.py:91-92`), so they do not catch it.

**Read in the code, not reproduced.** To reproduce: create a game with `time_control`, play a few moves, approve a rewind and look at `clock` in the next `STATE_UPDATE` (it should come as `null`).

**Likely fix.** On the rewind path, after redoing, recreate the clock from the game's `time_control`, with the time each player had at the point rewound to, or at least with the time they had before the rewind. Choosing which is a product rule.

**In Rust:** the clock continues after the rewind (decision 4 of the server design).

## 3. Decision history accepts the token of another game

**What happens.** `GET /games/{game_id}/overrides/history` (`src/goa2/server/routes_overrides.py:100-138`) receives the player through `PlayerDep`, which only checks that the token exists; the route does not check that the token is **from this** game. It answers the whole history and uses the token's `player.hero_id` as the viewer to mask the face-down cards. With the token of another game in which the hero has the same id as a hero of this one (e.g. both games have Arien), the label shows that hero's face-down cards as if they were the one looking.

**Read in the code, not reproduced.** To reproduce: create two games with a hero in common, commit a face-down card in the first and ask for its history with that hero's token in the second.

**Likely fix.** Check `player.game_id == game_id` (or the `PlayerDep` equivalent) and answer 403 otherwise.

**In Rust:** answers 403 (F5; the difference is in the comparator's list, section 7 of the server design).

## 4. `reveal_player` with `args` that is not an object drops the connection

**What happens.** In `create_proposal` (`src/goa2/server/overrides.py:96-100`) the `reveal_player` family does `raw_args = data.get("args") or {}` and then `raw_args.get("hero_id", "")`. With `args` truthy and not an object (a text, a number, a list with items), `raw_args` has no `.get` and an `AttributeError` comes out. The handler (`_handle_override_message`, `src/goa2/server/ws.py`) only catches `ValueError`, so the exception rises to the WebSocket loop and the player's connection drops, instead of returning an `ERROR` like all the other malformed proposal inputs.

**Read in the code, not reproduced.** To reproduce: send `{"type": "PROPOSE_OVERRIDE", "family": "reveal_player", "args": "hero_arien"}` from a player.

**Likely fix.** Treat `args` that is not a `dict` as empty (or refuse with `ValueError("reveal_player requires a hero_id from this match")`), as is already done with missing `args`.

**In Rust:** answers `ERROR "reveal_player requires a hero_id from this match"` and the connection goes on (F7; difference (h) of the overrides in section 7 of the server design).

## 5. WebSocket with JSON that is not an object drops the connection (game and draft)

**What happens.** Both read loops do `data = json.loads(raw)` and right away `data.get("type")` (`src/goa2/server/ws.py:976` in the game and `src/goa2/server/draft_ws.py:124` in the draft) and only catch `json.JSONDecodeError`. A text that is valid JSON but not an object (`[]`, `null`, `7`, `"GET_VIEW"`) has no `.get`: an `AttributeError` comes out, the exception rises through the loop and the connection drops with no close frame (the client sees 1006). All the other malformed inputs of the same loop return an `ERROR` and the connection goes on.

**Reproduced in the draft** (F10, `tools/servidor/gravar_draft.py`, connections `dif-json-*`): sending `[]`, `null`, `"GET_VIEW"` or `7` through a lobby's WebSocket closes the socket with 1006. In the game, F8 had already seen the same in the `--sala` probe.

**Likely fix.** After the `json.loads`, `if not isinstance(data, dict)`: answer `{"type": "ERROR", ...}` and go on.

**In Rust:** answers `ERROR` and the connection goes on (draft: the read-only `ERROR`; game: `"Message must be a JSON object"`; section 7 of the server design).

## 6. Draft lobbies never leave memory

**What happens.** `DraftRegistry.remove` (`src/goa2/server/draft_registry.py`) exists, but nothing calls it: neither the cleanup, nor the end of the draft, nor an expiry time. Each `POST /drafts` keeps a `ManagedDraft` (state, tokens and the list of sockets) until the process dies. The per-IP creation limit (5 per hour) only slows it down; a server that stays up for weeks accumulates all the lobbies, including those nobody opened again.

**Read in the code, not reproduced.** To check: `grep -rn "draft_registry.remove\|registry.remove" src/goa2` only finds the comment in `bots.py`.

**Likely fix.** A cap on lobbies and an expiry (Rust uses 64 and 24 h, `GOA2_MAX_DRAFTS` and `GOA2_DRAFT_TTL_HOURS`), with the periodic cleanup that games already have.

**In Rust:** same as Python by default (decision 5: product caps are born off). With `GOA2_MAX_DRAFTS` or `GOA2_DRAFT_TTL_HOURS` on (suggestion for the Pi: 64 and 24 h), the oldest leaves at the cap and the expired one ceases to exist (F10; a test of each cap in `server/tests/draft.rs`).

## 7. Endless recursion in the topology with NebKher (`RecursionError`)

**What happens.** At a table with NebKher on `narrow_passages` Python overflows the stack in `topology.py`: `hex_in_scope` → `distance` → `are_connected` → `_ignored_for_units` → `unit_ignores_effect_due_to_immunity`, which consults the topology again.

**Reproduced** through the maps (Takahide hunt, `gravar_cobertura.py`): Widget, NebKher and Hanu against Takahide, Emmitt and Bain, player `group`, seeds 900 and 901; 1 of the 96 tables. The recorder now skips the table and counts the skipped ones.

**Likely fix.** Compute the immunity without going through the topological distance (or keep the result during the query), so that `are_connected` does not depend on itself.

**In Rust:** does not hang (the random games with NebKher on the 6 maps run to the end). With no reference game, the behavior in this situation is not checked; see "Not covered" in `docs/construcao.md`.

## 8. Upgrade answer with a `card_id` that is not text freezes the game

**What happens.** `ResolveUpgradesStep` (`src/goa2/engine/steps/cards.py:2494-2527`) reads `hero_id` and `card_id` from the `selection` of the `UPGRADE_PHASE` without checking the type and calls `_is_legal_upgrade`, which does `hero_id not in state.pending_upgrades` and `card_id not in legal_ids` (a `dict` and a `set`). With a `card_id` or `hero_id` that is a list or object (`{"hero_id": "hero_arien", "card_id": ["x"]}`) it raises `TypeError: cannot use 'list' as a set element (unhashable type: 'list')`. `process_stack` (`engine/handler.py:70`) **takes the step off the stack before calling `resolve`** and only puts it back if `resolve` returns; with the exception the step is lost. The exception rises to the WebSocket loop (`ws.py`, `_handle_submit_input`), the sender's connection drops (1006) and the stack is left empty: **every answer after that, from any player, returns `ERROR "No pending step to receive input"`** and the game does not move any more (only the vote rewind or the undo fix it). The `UPGRADE_PHASE` is simultaneous, so any player at the table can freeze the game with one message.

**Reproduced** in the final sweep (`tools/servidor/gravar_sessao.py --torta --torta-tipo UPGRADE_PHASE`, connection `torta-dif-upgrade-carta-lista`, server log with the `TypeError` and the `Exception in ASGI application`). The other forms (`hero_id` list, `card_id` object) come from the same line and were read in the code, not reproduced. The other requests (`CHOOSE_ACTION`, `SELECT_HEX`, `SELECT_NUMBER`, 52 to 66 malformed answers each) took nothing down: Python asks again.

**Likely fix.** In `resolve`, only look at the selection if `hero_id` and `card_id` are `str` (or catch the `TypeError` and treat it as an illegal answer); in general, have `process_stack` put the step back on the stack when `resolve` raises an exception because of the input.

**In Rust:** asks again (`ACTION_RESULT INPUT_NEEDED` and `STATE_UPDATE UPGRADE_PHASE`), the connection goes on and the game moves; `Session::answer` (`src/engine/session.rs`) already treats the `UPGRADE_PHASE` like Python's step, ignoring the answer that does not count (`card_id` or `hero_id` that is not text, hero with no upgrade, card not offered) and running the step again (section 7 of the server design, malformed answer).

## 9. A hero who loses his turn card before acting hangs the resolution

**What happens.** `resolve_next_action` (`src/goa2/engine/phases.py:372-404`) only looks at the heroes of `unresolved_hero_ids` that still have a `current_turn_card`, and `if not candidates: return` leaves the stack empty with no request. A hero who has not acted yet and loses his turn card stays in the list forever. As the last one, nothing pushes the next step: no `ActionComplete`, no request, the phase stays in `RESOLUTION` and the turn never ends. A defeated hero does not have the problem (`hero_defeated` takes him out of the list and closes the slot). Two things take the card of a hero who has not acted: (1) Mrak's DISCARD_SHIELD: `get_active_shield_cards` (`src/goa2/engine/effects.py:496`) also returns the `current_turn_card`, so the card in the unresolved slot is offered in the defense reaction (`steps/reactions.py:91`) and in a forced discard, and `DiscardCardStep` takes it from there (`discard_card(from_hand=False)` clears `current_turn_card`); its comment only thinks of the shield card *during its own turn*, when the hero is no longer in the list. (2) `RetrieveCardStep` (`steps/cards.py:1284`) also looks at `current_turn_card` (it is there for Brynn's "retrieve this card" in her own turn), so Emmitt's Time Capsule, which retrieves what the hero "discarded this turn", takes back the turn card of a hero who has not acted yet.

**How a game gets there, with legal choices only.** (1) Whisper's Swift Justice attacks Mrak (empty discard), who defends with Rock Solid; the card makes him perform its movement (`ForceDefenseCardMovementStep` runs `get_steps()`): Move 4, "You may retrieve a discarded card" (Mrak takes Rock Solid itself back) and a DISCARD_SHIELD bound to Rock Solid, which stays active for the round although the card is back in hand. Next turn Mrak plays Rock Solid as his turn card; before he acts, an enemy attacks him; the reaction offers Rock Solid (it is the `current_turn_card` of a shield); he chooses it. (2) A card that a closing step makes a hero discard at the end of a turn goes to the next turn's discard log (`end_turn` clears the log first, and the closing steps run after it): Gydion discards a card to Grenade's end-of-turn text, the round ends, he plays that same card next round, and Emmitt's Time Capsule, resolved before Gydion acts, offers it back ("retrieve all cards you discarded this turn"). Found by the league's search (`league --bot classic`, 4 of 1,152 games in 3v3: seeds 50020 and 50057 twice with Mrak at the table, route 1; 50094 with Emmitt and Gydion, route 2): the search's simulation guard (`unchanged ACTION_COMPLETE`) fired, and a live game would not have a guard.

**Reproduced.** In Python, with the state of `tests/engine/mrak/test_discard_shield.py` (`_state(with_shield=True)`) but with Rock Solid as `current_turn_card` of Mrak (state `UNRESOLVED`, face up), `unresolved_hero_ids = ["hero_mrak"]`, the shield bound to `rock_solid`, and `ReactionWindowStep` above `FindNextActorStep`: the reaction offers `['rock_solid', 'PASS']`; after answering `rock_solid`, `process_stack` returns with `execution_stack == []`, `input_request is None` and `unresolved_hero_ids == ['hero_mrak']`. Route 2 with the same state without the shield and `RetrieveCardStep(card_key="tc_card", hero_key="tc_hero")` above `FindNextActorStep` (`tc_card = "rock_solid"`, `tc_hero = "hero_mrak"`): the card goes to the hand, the stack is empty, no request, `unresolved_hero_ids == ['hero_mrak']`. Both read the reference and wrote nothing in it.

**Likely fix.** In `resolve_next_action`, before looking at the candidates, take from `unresolved_hero_ids` whoever has no `current_turn_card` and close his slot (`hero.resolve_current_card()`, as the defeat does); the hero loses his action, which is what losing the card means. The other way is not to offer the card of an unresolved hero as a shield: it changes the options of a request, which the first one does not.

**In Rust:** `resolve_next_action` (`src/engine/phases.rs`) does the first fix: the hero with no card leaves the list, his slot is closed with no card (`played` gets a `None`) and the turn goes on. Same options as Python in every request; the only difference is the state where Python hangs (`an_unresolved_hero_who_loses_his_turn_card_does_not_stall_the_turn` in `tests/pieces.rs`).
