# The frontend's contract with the backend

**v1 · 07/12/2026**: first version (REST, WebSocket, view, events, requests, rewinding the game, life cycle, ludoroo-ai × main, requirements for the Rust server).

## Sources and how to read

- **Frontend:** `goa2-frontend`, branch `master`, commit `973340e` (24/10/2026). The local copy was updated on 07/12 with a `fetch` of `master` and stays at that commit. Frontend paths start with `fe:` and are relative to the repository root (`fe:src/hooks/useGameSocket.ts:170`). There is no `CLAUDE.md` in the `master` frontend.
- **Reference backend (what Rust replaces):** `goa2-backend`, branch `ludoroo-ai`, commit `dc95744`. Paths with no prefix are relative to `src/goa2/` of that tree (`server/ws.py:895`).
- **Main backend (production):** the local checkout `/var/www/html/goa2/goa2-backend` is at `14dfefc` (10/09), **behind**. The real `main` of the original repository (`PedroVIOliv/goa2-backend`) is `0f9f937` (01/11), checked with `git ls-remote` on 07/12. I compared against `0f9f937`. It is exactly the starting point of `ludoroo-ai` (`merge-base` = `0f9f937`).
- The backend has its own guide, `docs/CLIENT_INTEGRATION_GUIDE.md` (2,353 lines). I used it as a lead. Everything below was checked in the code.
- **Measurements:** made with the reference Python in random games. The script lives at `/home/jonathan/.claude/jobs/fb16804f/tmp/contrato-frontend/measure.py`. Values in bytes of compact JSON (`pydantic_core.to_json`, the same serializer as the server, `server/ws.py:252`).
- What I could not confirm in the code is marked **unconfirmed**.

## Summary: what changes the Rust design

1. **The frontend talks to the game only through the WebSocket.** From the game's REST it only uses create game, spectator link, share replay, decision history and bug report. The REST move routes (`/cards`, `/input`, `/rollback`...) exist, but the frontend calls none of them (section 2).
2. **Each change generates a `STATE_UPDATE` with the whole view, for each recipient.** The view is 90 to 130 KB, and 73 KB of it is the board, which is almost entirely fixed. The frontend replaces the whole view on every message (`fe:src/hooks/useGameSocket.ts:208`), so the board always has to go (section 4).
3. **Events are what the frontend animates and writes to the log.** It reads `event_type`, `actor_id`, `target_id`, `from_hex`, `to_hex` and `metadata` keys by type. The 38 types and the 70 constructions are cataloged in section 5. For the engine this means:
   - each step has to produce the complete event, not just "there was an event";
   - in the same order, including those of steps that aborted;
   - including the event that comes out together with a decision request (`CARD_SELECTED_FOR_GUESS`).
4. **The per-player view and the event filter are hidden-information rules.** Both run over the state **after** the change. The event filter replaces with `null` any `metadata` text that is the id of a card hidden from the recipient (section 5.3). Rust needs the same filter, or events that already come out with the visibility marked.
5. **Decision requests have one format per type** (`InputRequest.to_dict`, `domain/input.py:210`). The context keys of each step become top-level keys. The frontend recognizes two requests by the **prompt text** (`direction` and `line of spaces`), so the texts are part of the contract (section 6).
6. **There are two "go backs":**
   - the **undo** (`ROLLBACK`): a snapshot of the state per game, only during the acting player's turn;
   - the **game rewind** (`rewind`, by vote): rebuilds the game from the seed and the decision log.

   Neither keeps a list of states. The rewind requires a decision log and a deterministic engine. Turning off the undo cannot remove the "Confirm your action." request, which Python keeps even without a snapshot (section 7).
7. **Between ludoroo-ai and main, the frontend only notices 3 rules and 7 menu cuts.** They are the items of `docs/diferencas-de-regra.md`. The message format does not change (section 10).

## 1. Transport

- The browser calls everything at `/api/...` on the same origin as the app. The Cloudflare Worker (`fe:worker/index.ts:20-75`) does the following:
  - strips the `/api` prefix and forwards to `BACKEND_ORIGIN`;
  - forwards the WebSocket upgrade request intact (`/games/{id}/ws`) and returns the 101 response as it came;
  - adds `CF-Access-Client-Id`/`Secret` when configured;
  - discards `Set-Cookie`;
  - rewrites in `Location` any header that cites the backend.
- `VITE_API_URL` defaults to `/api` (`fe:src/api/rest.ts:6`). The WebSocket URL is built as `ws(s)://<host>/api/games/{id}/ws?token=<token>` (`fe:src/hooks/useGameSocket.ts:156-168`).
- The backend does not need CORS behind the Worker. It still accepts `GOA2_CORS_ORIGINS` and `GOA2_CORS_ORIGIN_REGEX` (`server/app.py:186-200`).
- **Unconfirmed:** the production uvicorn configuration (the repository has no `docker-compose` or `Dockerfile`). The `[standard]` uvicorn defaults are:
  - WebSocket ping every 20 s;
  - `permessage-deflate` on.

  Both matter for Cloudflare (idle connection) and for bandwidth.

## 2. REST

Errors come out as `{"detail": "<text>"}`. The domain exceptions have a fixed status (`server/app.py:202-229`):

| Exception | Status |
|---|---|
| `GameNotFoundError` | 404 |
| `AlreadyCommittedError` | 409 |
| `CardNotInHandError` | 404 |
| `InvalidPhaseError` | 409 |
| `NotYourTurnError` | 403 |
| `DraftError` | its own status |
| `ValueError` | 400 |

Body validation gives FastAPI's 422, with `detail` as a list. The frontend accepts `detail` in any form and falls back to a generic text (`fe:src/api/rest.ts:59-61`, `fe:src/api/bugReports.ts:38-40`).

**Authentication.** `Authorization: Bearer <token>` (`server/auth.py:27-49`):

| Situation | Status |
|---|---|
| No header | 401 `"Missing or invalid Authorization header"` |
| Unknown token | 401 `"Invalid token"` |
| Token of another game | 403 `"Token does not match this game"` |

The token is a `uuid4().hex` (32 hexadecimal characters) per hero, plus one spectator token per game (`server/registry.py:113-121`).

### 2.1 Endpoints that the `master` frontend calls

| Method and path | Body / parameters | Response | Relevant errors | Who calls it in the frontend | Backend |
|---|---|---|---|---|---|
| `GET /heroes/metadata?include_playtest=true\|false` | — | `[{"id": "<hero name>", "difficulty_stars": int}]`, in the order of the stars table; playtest at the end | — | `fe:src/components/pages/CreateGame.tsx:44` | `server/routes_heroes.py:18-20`, `data/heroes/registry.py:121-141` |
| `POST /games` | `{map_name, red_heroes:[name], blue_heroes:[name], cheats_enabled, game_type:"QUICK"\|"LONG", time_control: TimeControlConfig\|null, player_names:{hero name: player name}}` (`fe:src/api/rest.ts:35-63`) | 201 `{game_id, player_tokens:[{hero_id, token}], spectator_token}` | 400 (game type, invalid hero), 404 (map), 429 with `Retry-After` (5 creations per hour per IP, adding up games and drafts, `server/rate_limit.py:13`, `:87-104`) | `fe:src/components/pages/CreateGame.tsx:102` | `server/routes_games.py:91-164` |
| `GET /games/{id}/spectator-token` | Bearer of a player or spectator | `{game_id, spectator_token}` | 401/403/404 | `fe:src/components/ui/ShareLinksPanel.tsx:76` | `server/routes_games.py:214-227` |
| `POST /games/{id}/share` | Bearer of a player | 201 `{token, url:"/shared/<token>"}` | 403 (spectator), 404 (no replay), 409 (game with no winner) | `fe:src/components/ui/ReplayShareButton.tsx:45` | `server/routes_games.py:230-247`, `server/share_mint.py` |
| `GET /games/{id}/overrides/history` | Bearer | `{total, decisions:[{index, type, round, turn, hero_id, label, superseded}]}`; the `label` hides a face-down card | 404 | `fe:src/components/ui/OverridePanel.tsx:864` | `server/routes_overrides.py:100-137` |
| `GET /overrides/schema` | — | `{ops:[{name, family:"patch"\|"unstick", label, description, args_schema:<Pydantic JSON Schema>}]}`, 19 operations, order (family, name) | — | `fe:src/components/ui/OverridePanel.tsx:664` (builds a form from `args_schema.properties[*].type/anyOf` and `required`, `:681-710`) | `server/routes_overrides.py:25-43`, `engine/overrides.py:162-812` |
| `POST /games/{id}/bug-reports` | Bearer; `{title (1-120), description (up to 4000)}` | 201 `{id, game_id, title, description, reporter_hero, decision_index, round, turn, status, created_at, resolved_at}` | 429 (per-game limit) | `fe:src/components/ui/BugReportModal.tsx:41` | `server/routes_bug_reports.py:28-51` |
| `GET /drafts/modes` | — | `[{name, description}]` | — | `fe:src/components/draft/LobbyPhase.tsx:58` | `server/routes_draft.py:159-161` |
| `GET /drafts/maps` | — | `[map name]` | — | `fe:src/components/draft/LobbyPhase.tsx:61`, `fe:src/components/pages/CreateGame.tsx:48` | `server/routes_draft.py:164-167` |
| `POST /drafts` | `{host_name, map_name?, game_type?, draft_mode?, cheats_enabled?, max_hero_stars?, time_control?}` | 201 `{draft_id, player_id:"p1", player_token, spectator_token}` | 400, 404 (map), 429 | `fe:src/components/pages/DraftCreate.tsx:26` | `server/routes_draft.py:170-202` |
| `POST /drafts/{id}/join` | `{display_name}` (cut at 20 characters) | `{draft_id, player_id, player_token}` | — | `fe:src/components/draft/JoinScreen.tsx:21` | `server/routes_draft.py:240-249` |
| `GET /drafts/{id}` | Draft Bearer | `DraftView = {draft, you, game_id, game_token}` | — | `fe:src/components/pages/DraftLobby.tsx:38` | `server/routes_draft.py:252-257` |
| `PATCH /drafts/{id}/settings` | Host Bearer; optional fields (an explicit `time_control: null` turns it off) | `DraftView` | 400, 403 | `fe:src/components/draft/LobbyPhase.tsx:79` | `server/routes_draft.py:205-237` |
| `POST /drafts/{id}/team` · `/leave-team` · `/randomize-teams` · `/captain` · `/start` · `/action` · `/claim` | `{team}` · — · — · `{player_id}` · — · `{hero}` · `{hero}` | `DraftView` | 400, 403 | `fe:src/components/draft/LobbyPhase.tsx:131-376`, `fe:src/components/draft/DraftingPhase.tsx:51`, `fe:src/components/draft/ClaimingPhase.tsx:36` | `server/routes_draft.py:260-381` |
| `GET /shared/{token}` | — | `{setup, decisions}` | 404 | `fe:src/api/replay.ts:191` (`ReplayViewer`) | `server/routes_shares.py:61-65` |
| `GET /shared/{token}/state?decision=N` | — | group `{start, keyframe:{view, position, winner}, patches:[[RFC 6902]]}` in brotli (or gzip, old shares) | 404, 500 | `fe:src/api/replay.ts:214` | `server/routes_shares.py:68-130` |

The `claim` that completes the draft creates the game inside the request. The `DraftView` then carries `game_id`, and each player's `game_token` comes from `md.player_game_tokens` (`server/routes_draft.py:107-153`, `server/draft_ws.py:22-37`).

**Administration routes** (they only exist with `GOA2_REPLAY_API` or `GOA2_ADMIN_TOKEN`; administrator Bearer; `server/admin.py`, `server/app.py:170-184`). The frontend uses them in the `/replays` and `/reports` pages:

| Route | Who calls it | Backend |
|---|---|---|
| `GET /replays` | `fe:src/components/pages/ReplayList.tsx:37` | `server/routes_replays.py:127` |
| `GET /replays/{id}` | `fe:src/api/replay.ts:111` | `:163` |
| `GET /replays/{id}/state?decision=\|round=&turn=` (returns the **omniscient** view, `reveal_all`) | `fe:src/api/replay.ts:115` | `:199` |
| `POST /replays/{id}/share` | `fe:src/components/ui/ShareCell.tsx:38` | `:188` |
| `GET /shares` | `fe:src/components/pages/ReplayList.tsx:42` | `server/routes_shares.py:31` |
| `DELETE /shares/{token}` | `fe:src/components/ui/ShareCell.tsx:69` | `:47` |
| `GET /bug-reports` | `fe:src/components/pages/BugReports.tsx:23` | `server/routes_bug_reports.py:54` |
| `PATCH /bug-reports/{id}` | `fe:src/components/pages/BugReports.tsx:44` | `:59` |
| `DELETE /bug-reports/{id}` | `fe:src/components/pages/BugReports.tsx:57` | `:73` |

### 2.2 Endpoints that the frontend does not use

| Route | What it does | Note |
|---|---|---|
| `GET /heroes` | list of names | `fetchHeroes` exists in `fe:src/api/rest.ts:23`, but no component calls it. The root `CLAUDE.md` uses the route as the proxy's liveness test |
| `GET /games/{id}` | `{view, input_request, awaiting_input, winner, hero_names}` | `server/routes_games.py:250-268` |
| `POST /games/{id}/ready` | the same as `SET_READY`, but it **notifies** the WebSockets | `:167-211` |
| `POST /games/{id}/cards`, `/uncommit`, `/pass`, `/planning-done`, `/input`, `/advance`, `/rollback`, `/cheats/gold` | the same moves as the WebSocket | `:271-612`. **They do not notify the WebSockets**: they only relay expired-clock events (`server/time_control.py:685-723`). They serve tests and scripts |
| `POST /games` with `bots: {hero_id: {kind:"random"\|"heuristic"\|"ismcts", search?}}` | game with bots on the server | only in `ludoroo-ai` (`server/models.py:16-53`). The `master` frontend does not send `bots` |

## 3. Game WebSocket

### 3.1 Connection and identity

- `GET /games/{game_id}/ws?token=<token>` (`server/ws.py:895-925`). The token goes in the query, not in a header.
- Before accepting, the server closes with its own code. The client treats 4001-4004 as final and does not retry (`fe:src/api/socket.ts:3-6`):

| Code | Reason |
|---|---|
| 4001 | `"Invalid token"` |
| 4003 | `"Token does not match game"` |
| 4004 | `"Game not found"` |

- **One socket per player token.** A new socket with the same token replaces the old one. The old one is closed with 4002 `"Connection superseded by a newer session"` (`server/ws.py:245-249`, `:932-952`). The spectator token accepts **any number** of sockets (`:936-937`).
- On connecting, the server immediately sends a `STATE_UPDATE` **with no events**, built for that recipient (`:943-944`). On a player's first connection, it marks the game as "someone joined" and saves (`:954-956`).
- **Who is who.** The client discovers its own hero from the view: it is the only hero whose `deck` comes as a list. For the others, it comes as `{count}` (`fe:src/hooks/useGameSocket.ts:604-613`). The server does not send the `hero_id` explicitly.

### 3.2 Client to server messages

All text is JSON. Invalid JSON gets `{"type":"ERROR","detail":"Invalid JSON"}` (`server/ws.py:967-974`). A spectator can only send `GET_VIEW`. Anything else gets `ERROR "Spectators can only GET_VIEW"` (`:978-983`).

| `type` | Fields | Who sends it in the frontend | Handling |
|---|---|---|---|
| `COMMIT_CARD` | `card_id`, `client_action_id?` | `fe:src/hooks/useGameSocket.ts:417` | `server/ws.py:443-474` |
| `UNCOMMIT_CARD` | — | `:424` | `:477-507` |
| `PASS_TURN` | — | `:429` | `:592-612` |
| `FINISH_PLANNING` | — | `:436` | `:570-589` |
| `SUBMIT_INPUT` | `selection`, `request_id` (echo of the request) | `:446-461` | `:405-440` |
| `ROLLBACK` | — | `:441` | `:615-638` |
| `STARTING_POSITION` | `op:"move", destination:{q,r,s}` · `op:"request_swap", target` · `op:"respond_swap", request_id, accept` · `op:"cancel"` | `:411` | `:510-546` |
| `SET_READY` | `ready: bool` | `:468` | `:549-567` |
| `CHEATS_GOLD` | `hero_id`, `amount` | `:560` | `:641-690` |
| `GET_VIEW` | — | `:463` | `:1135-1137` |
| `PING` | `target: {kind:"HEX", hex} \| {kind:"CARD", hero_id, zone, index?}` | `:473` | `:988-1006` |
| `POINTER` | `x, z` (numbers from -100 to 100) · `target_hero_id, zone` · `hidden:true` | `:483-533` | `:1013-1055` |
| `PROPOSE_OVERRIDE` | `family`, `op?`, `args?`, `to?` | `:537`, `:549` | `:838-876` |
| `VOTE_OVERRIDE` | `proposal_id`, `approve` | `:543` | `:882-887` |
| `CANCEL_OVERRIDE` | `proposal_id` | `:555` | `:889-892` |

Details that the frontend takes advantage of:

- **`client_action_id`.** The frontend attaches it to the 9 measured mutations (`fe:src/hooks/useGameSocket.ts:61-71`, `:400-402`). The server only accepts `[A-Za-z0-9._:-]{1,64}` (`server/ws.py:95`) and returns the value in the response and in the author's own `STATE_UPDATE` (`:1172-1176`, `:312-313`). It only serves to measure latency.
- **Rate limits on the server.**
  - A `PING` less than 0.45 s after the previous one is silently dropped (`server/ws.py:62`, `:989-992`). `PING` is also dropped in the RESOLUTION and LEVEL_UP phases (`:80`, `:996-997`).
  - A `POINTER` under 0.06 s is dropped (`:63`).
  - The client already limits to 500 ms and 60 ms (`fe:src/hooks/useGameSocket.ts:57-58`).
- **Valid zones.**
  - `POINTER`: `COMMIT PLAYED ULTIMATE DECK DISCARD SPELLBOOK STATUS WISH HAND SHEET`, and `target_hero_id` has to start with `hero_` (`server/ws.py:64-77`, `:1033-1041`).
  - Card `PING`: `CURRENT EXTRA PLAYED DISCARD ULTIMATE CAST` (`:78`). The target has to exist at the table (`:101-173`).

### 3.3 Server to client messages

| `type` | Format | When | The frontend |
|---|---|---|---|
| `STATE_UPDATE` | `{type, view, input_request?, awaiting_input:[hero_id], winner?, hero_names?, events?, client_action_id?}` (`server/ws.py:210-239`) | on connecting; on `GET_VIEW`; after every mutation, to everyone; after an expired deadline, a bot move and an applied override | replaces `view`, `inputRequest`, `awaitingInput` and `winner`; sends `events` to the animation and to the log (only the last 100) (`fe:src/hooks/useGameSocket.ts:174-231`) |
| `ACTION_RESULT` | `{type, result_type:"INPUT_NEEDED"\|"ACTION_COMPLETE"\|"PHASE_CHANGED"\|"GAME_OVER", current_phase, events, input_request, awaiting_input, winner, client_action_id?}` (`server/ws.py:193-207`) | only to whoever sent the mutation | uses `input_request`, `awaiting_input` and `winner`. **Ignores the events**, which arrive again in the `STATE_UPDATE` (`fe:src/hooks/useGameSocket.ts:233-244`) |
| `READY_UPDATED` | `{type, hero_id, ready}` | response to `SET_READY` | ignores (`:246-249`) |
| `STARTING_POSITION_UPDATED` | `{type}` | response to `STARTING_POSITION` | not handled (falls out of the `switch`) |
| `PING` | `{type, ping_id: uuid hex, hero_id, target}` | to everyone, including the sender and the spectators (`server/ws.py:176-190`) | shows for 3.6 s, keeps up to 8 (`fe:src/hooks/useGameSocket.ts:251-271`) |
| `POINTER` | `{type, hero_id, x?, z?, target_hero_id?, zone?, hidden?}` | to everyone **except** the sender (`server/ws.py:1044-1052`) | erases a pointer that has stood still for more than 4 s (`fe:src/hooks/useGameSocket.ts:141-154`) |
| `OVERRIDE_PROPOSED` | `{type, proposal_id (12 hex), proposer_hero_id, family, op, args, to, summary, eligible_voters, threshold, tally:{yes,no}, expires_at (epoch seconds, float)}` (`server/overrides.py:153-167`) | to everyone, including spectators | |
| `OVERRIDE_UPDATED` | `{type, proposal_id, tally}` | a vote that does not decide | |
| `OVERRIDE_RESOLVED` | `{type, proposal_id, outcome:"applied"\|"rejected"\|"expired"\|"cancelled", tally, reason?:{code, message}}` | decision | shows for 6 s |
| `PLAYER_LINK_REVEALED` | `{type, hero_id, token}` | `reveal_player` approved; **only to players**, never spectators (`server/ws.py:705-715`) | |
| `ERROR` | `{type, detail}` | validation or rule error | shows for 5 s |

### 3.4 Order and guarantees

- **Two locks per game** (`server/registry.py:49-50`):
  - `outbound_lock` serializes all sending of that game;
  - `lock` serializes the state changes.

  The order is always `outbound_lock` and then `lock`.
- **Order in a mutation** (`server/ws.py:1082-1237`):
  1. Debits the clock time and applies the deadlines already expired. This generates `TIMER_EXPIRED` events (`:1093-1097`).
  2. Runs the command.
  3. Puts the clock events **in front of** the response's events (`:1152-1157`).
  4. Saves the game and schedules the next deadline (`finalize_timed_mutation`, `:1159-1160`).
  5. Sends the author the response (`ACTION_RESULT`, `READY_UPDATED`, `STARTING_POSITION_UPDATED` or `ERROR`), with the events filtered for them.
  6. Sends the author's `STATE_UPDATE`.
  7. Sends the `STATE_UPDATE` of each other player and of the spectators. All are built from the **same** state, under the same lock (`:1205-1232`).
- **Rule errors.** `NotYourTurnError`, `InvalidPhaseError`, `CardNotInHandError` and `ValueError` become `ERROR` only for the author. If a deadline had expired, the clock events go to everyone in a `STATE_UPDATE` (`:1253-1266`). Any other exception brings down the socket loop. What falls is the author's connection, not the game. The client reconnects, because the close code is not final.
- **An invalid answer is not an error.**
  - A `selection` outside the options makes the step ask again. An `ACTION_RESULT` comes out with a new request and a **different** `request_id` (`engine/handler.py:26-44`, `:83-95`).
  - An old `request_id` is an error: `ValueError` "does not match pending request", which becomes `ERROR`.
- **Mutations that do not come from a client** also send `STATE_UPDATE` to everyone:
  - expired deadline (`server/time_control.py:747-793`);
  - bot move (`server/bots.py:252-257`);
  - applied override (`server/ws.py:803-808`);
  - `ready` through REST (`server/routes_games.py:200-210`).
- **Spectators receive a single message.** The spectator message is the same for all and is serialized once (`server/ws.py:315-319`, `:352-371`).
- **Dead sockets.** They are removed on sending, without bringing down the rest (`:374-384`).

### 3.5 Reconnection (client)

- The client gives up on a handshake after 10 s (`fe:src/api/socket.ts:9`).
- The wait between attempts starts at 1 s and doubles up to 10 s (`:10-11`, `:162-168`).
- When the tab or the network comes back, it tries again immediately (`:120-127`).
- The codes 4001-4004 stop the attempts. There is a button to try again (`fe:src/hooks/useGameSocket.ts:569-572`).
- On reconnection, the whole state arrives in the initial `STATE_UPDATE`. Nothing is resent. The client's event log keeps what it had already seen.

### 3.6 Draft (read-only WebSocket)

- `GET /drafts/{id}/ws?token=` (`server/draft_ws.py:81-144`). The close codes are the same (4001, 4003, 4004). There is no socket replacement per token.
- The server sends `{"type":"STATE_UPDATE", draft, you, game_id, game_token}` on connecting and after each change made through REST (`:53-78`).
- From the client, only `GET_VIEW` is accepted. The rest gets `ERROR`.
- Who uses it in the frontend: `fe:src/hooks/useDraftSocket.ts:30-60`.

## 4. Per-player view

**Who builds it:** `build_view(state, for_hero_id)` (`domain/views.py:25-131`). The board comes from `_build_board_view` (`:508-569`), built **once per send** and reused for all (`server/ws.py:300-304`). Who calls it:

- `_build_state_update` (`server/ws.py:210-239`);
- REST (`server/routes_games.py:186`, `:259`);
- replay and sharing, with `reveal_all=True` (`server/replay.py:677-696`);
- the bot (`automata/observation/projector.py:100`).

**Structure** (key order as in Python):

```
phase, round, turn, current_actor_id, unresolved_hero_ids, unresolved_cards,
active_zone_id, battle_zones, wave_counters, cheats_enabled, tie_breaker_team,
teams{RED,BLUE}, board, effects, markers, tokens, board_entities, hero_pieces,
card_guess, card_reveal, starting_position, time_control, clock
```

- **`teams[color]`** (`:210-220`): `color, life_counters, starting_life_counters, heroes[], minions[]`.
  - Hero (`:257-328`): `id, name, title, team, level, gold, items, wish_cast_count, rune_slots, hand, hand_size, deck, spellbook, cast_spells, played_cards, current_turn_card, extra_turn_card, can_commit_second_card, discard_pile, ultimate_card`.
  - Minion (`:331-339`): `id, type, team, value, is_heavy`.
- **Card, full view** (`:356-395`): `id, name, image_id, tier, color, primary_action, primary_action_value, secondary_actions, effect_id, effect_text, initiative, state, is_facedown, is_ranged, range_value, radius_value, item, is_active` and, on spells, `spell_rank`.
- **Face-down card seen by another** (`:396-415`): without `id`, `name`, `image_id`, `is_ranged`, `range_value`, `radius_value`; `item: null`. The values come from the visible face (`current_*`).
- **`board`**: `map`, `tiles{"q_r_s": {hex, zone_id, is_terrain, occupant_id, spawn_point}}`, `zones{id: {id, neighbors, spawn_points}}`, `entity_locations{id: hex}`.
- **`unresolved_cards`**: only in RESOLUTION. `[{hero_id, initiative, card}]` in the real order of action. The order takes into account the coin, ties between teams and Emmitt's Reverse Time (`:134-207`).
- **`tokens`**: sorted by id. `{id, name, token_type, owner_id, is_facedown, is_passable, hex}` (`:609-644`).
- **`clock`**: `public_clock_view` extrapolated to the instant of sending (`domain/time_control.py:413-451`). The frontend notes `client_received_at_ms` on receiving (`fe:src/hooks/useGameSocket.ts:202-207`).
- **`starting_position`**: `{destinations, swap_targets, requests:[{id, from, to}]}`. Only for the hero itself, and only in R1T1 PLANNING with no committed card (`engine/starting_positions.py:175-193`).

**What stays hidden from whoever is not the owner** (`domain/views.py:223-415`; rule: visibility depends on the card's face, not on the team):

| Item | Owner sees | Other players and spectator see |
|---|---|---|
| `hand` | the cards | `[]` and `hand_size` |
| `deck` | list of cards | `{count}` |
| `spellbook` | the spells | `{count}` (`null` for whoever has no spells) |
| `current_turn_card`, `extra_turn_card`, `ultimate_card` | full | full if face up; otherwise, the masked face |
| `played_cards`, `discard_pile` | a face-down card also masked | same |
| `items` | the current ones | during LEVEL_UP, the snapshot from before the phase (`state.upgrade_reveal_snapshot`), so as not to reveal the chosen upgrade (`:236-238`, `:267`) |
| `can_commit_second_card` | true in the two-card window (Emmitt) | always `false` |
| `extra_turn_card` in PLANNING | the first committed card of whoever plays two (`:249-255`) | masked, if face down |
| face-down tokens (mines) | the real type | `token_type:"mine"`, `name:"Mine"` (`:627-632`) |
| `starting_position` | their own | `null` |
| `card_guess`, `card_reveal` | public; the card shows up only after being revealed | same |

The spectator receives `build_view(state, None)`: nobody is the owner (`server/ws.py:316`).

**Decision request per recipient** (`server/visibility.py:21-78`):

- The `input_request` goes only to whoever can answer: the hero itself, everyone on the team if the request is `"team:COLOR"`, or everyone if it is `"simultaneous"`.
- In the simultaneous upgrade request, each one receives only their own entry of `players`. Whoever has no pending upgrade receives no request.
- The spectator never receives it.
- `awaiting_input` (who is being waited for) is public and goes to everyone.

**Measurements** (random game, view every 10 decisions):

| | 3×3 (2,894 decisions) | 5×5 (3,018 decisions) |
|---|---|---|
| player view | median 99 KB, max. 105 KB | median 110 KB, max. 129 KB |
| spectator view | 89 KB / 96 KB | 99 KB / 120 KB |
| board inside the view | 73 KB (almost fixed) | 73 KB |

## 5. Events

### 5.1 Format

`GameEvent` (`domain/events.py:80-88`), serialized with `model_dump()` everywhere. The keys always appear, in this order, and are `null` when empty:

```json
{"event_type": "UNIT_MOVED", "actor_id": "hero_arien", "target_id": null,
 "from_hex": {"q": 0, "r": 1, "s": -1}, "to_hex": {"q": 1, "r": 0, "s": -1},
 "metadata": {"range": 3}}
```

- `event_type` is text: the value of `GameEventType`, 38 values (`domain/events.py:19-70`).
- `from_hex` and `to_hex` are `{q,r,s}`, not `Hex` objects.
- In `metadata` go ids as text, enum values as text, integers, booleans, lists and a dictionary (`rune_slots`).
- The type in the frontend (`fe:src/types/game.ts:557-605`) mirrors the same 38 types and accepts an unknown type.

### 5.2 Emission rules (what the Rust engine has to reproduce)

- **Almost every event is born in a step.** The step returns the list in `StepResult.events`. The loop gathers everything up to the next decision (`engine/handler.py:47-101`). By construction (`GameEvent(` in the code):

| Where | Constructions |
|---|---|
| engine steps and `effect_manager` | 66 |
| `takahide_effects` | 2 |
| server (2 cheat gold, 1 clock) | 3 |

- **Events of aborted steps also come out** (`engine/handler.py:76-77`).
- **A step can emit and ask for a decision in the same result.** The events come out with the request: `GuessCardColorStep` emits `CARD_SELECTED_FOR_GUESS` only once, controlled by `selection_announced` (`engine/steps/selection.py:1015-1030`).
- **The events of a command are all those of the processing until it stops.** Stopping is: next decision, empty stack or end of game. These events go in `SessionResult.events` (`engine/session.py:30-37`, `:387-419`).
- **Planning commands have no events**, except the last one, which triggers the reveal and the resolution (`engine/session.py:364-385`).
- **Clock events come in front** (`server/ws.py:1152-1157`, `server/time_control.py:839-844`).
- **The option rehearsal uses "did any event come out?" as the signal of effect** (`engine/probe.py`). So the set of events up to the first decision is also a menu rule (`docs/pesquisa/inventario-do-motor.md`, area 9).

### 5.3 Per-recipient filter

`events_for_viewer(events, state_after, hero_id)` (`server/visibility.py:216-269`) is applied:

- in each recipient's `STATE_UPDATE` (`server/ws.py:310-311`, `:317-318`);
- in the author's `ACTION_RESULT` (`:1165-1171`);
- in the REST responses (`server/routes_games.py:81`).

What the filter does:

1. `GUESSED_CARD_REVEALED` and `CARD_REVEALED` pass through whole. They are public reveals on purpose (`:229-243`).
2. In the others, `metadata` is walked in depth (`:165-207`). Every string that is the id of a card **that the recipient does not see in the state after the change** becomes `null`.
   - In keys that contain `card` or `spell`, a string equal to the **name** of a hidden card also becomes `null`.
   - In keys that contain `card` or `spell`, the lists lose the `null`s.
3. `TOKEN_PLACED` of a face-down token that does not belong to the recipient comes out with `token_type:"mine"` (`:258-265`). `MINE_TRIGGERED` reveals on purpose.

Card visibility follows `_card_visible_to` (`:118-132`):

- hand, deck and spellbook: only the owner;
- played and discard: if face up;
- turn card and ultimate: the owner, or if face up.

### 5.4 Catalog

Legend of the columns:

- **Fields:** which of `actor_id` (A), `target_id` (T), `from_hex` (F) and `to_hex` (P) the step fills in.
- **Frontend:** **anim** = 3D animation; **log** = log text (`fe:src/utils/eventLogText.ts:111-317`); **other** = another screen.

The Python paths are relative to `src/goa2/`; `steps/` is `engine/steps/`.

| Type | Emitted in (step) | Fields | `metadata` | Frontend |
|---|---|---|---|---|
| UNIT_MOVED | `steps/movement.py:277` `MoveUnitStep` (A = the moved unit) | A F P | `range` | log (distance from F to P) |
| | `steps/movement.py:1618` `DirectionalMoveUnitsStep` | A F P | `direction`, `simultaneous` | log |
| TOKEN_MOVED | `steps/markers.py:936` `MoveTokenStep` | A T F P | `range` | log |
| | `steps/markers.py:170` `PlaceTokenStep` (token moved to another place) | A T F P | `token_type`, `replaced: true` | log (`replaced` changes the text) |
| | `steps/movement.py:1005` `PlaceUnitStep` (when the placed one is a token; A = who acts, T = token) | A T F P | — | log |
| UNIT_PLACED | `steps/movement.py:1013` `PlaceUnitStep` (A = unit) | A F P | — | log |
| | `steps/movement.py:538` `FastTravelUnitStep` | A F P | — | log |
| | `steps/combat.py:1299` `RespawnMinionAtHexStep._place_minion` | A F P | — | log |
| | `steps/combat.py:1450` `RespawnMinionAtHexStep._resolve_legacy` | A F P | — | log |
| | `steps/pieces.py:187` `SpawnHeroPieceStep` | A T P | `owner_hero_id` | log |
| TOKEN_PLACED | `steps/markers.py:237` `PlaceTokenStep` | A T P | `token_type` (becomes `"mine"` in the filter) | log |
| BOARD_ENTITY_PLACED | `steps/markers.py:831` `PlaceTurretStep` | A T F P | `entity_kind`, `is_obstacle` | log (F present = "moved") |
| UNIT_PUSHED / TOKEN_PUSHED | `steps/movement.py:1386` `PushUnitStep` (A = who pushes, T = pushed) | A T F P | `distance`, `collision` | log |
| UNITS_SWAPPED | `steps/movement.py:1104` `SwapUnitsStep` | A T F P | — | log |
| COMBAT_RESOLVED | `steps/combat.py:320` `ResolveCombatStep` (5 outcomes, `:345-406`) | A T | `attack_value`, `defense_value` (int or `null`), `modifier_value`, `outcome: "DEFEATED"\|"BLOCKED"` | **anim** (attacker's advance, `fe:src/components/board3d/anim/AnimatedUnit.tsx:116-128`; number or BLOCKED floating, `fe:src/components/board3d/anim/CombatEffects.tsx:145-155`), log |
| UNIT_DEFEATED | `steps/combat.py:573` `DefeatUnitStep` | A T | — | log |
| | `steps/combat.py:950` `CheckMinionProtectionStep._defeat_events` | A T | — | log |
| UNIT_REMOVED | `steps/combat.py:480` `RemoveUnitStep` | T F | — | log |
| | `steps/pieces.py:501` `RemoveHeroPieceStep` | A T F | `owner_hero_id`, `voluntary` | log |
| TOKEN_REMOVED | `steps/markers.py:104` `RemoveTokenStep` | A T F | `effects_removed` | log |
| | `steps/combat.py:847` `CheckMinionProtectionStep` | A T F | `effects_removed` | log |
| | `steps/combat.py:1089` `RespawnHeroStep` | A T F | `reason: "respawn"` | log |
| | `steps/phases.py:229` `EndPhaseCleanupStep._clear_tokens` | A T F | `effects_removed` | log |
| BOARD_ENTITY_REMOVED | `steps/markers.py:866` `RemoveTurretStep` | A T F | `entity_kind: "turret"` | log |
| EFFECT_CREATED | `steps/effects.py:257` `CreateEffectStep` (A = who acts or `"system"`) | A | `effect_type`, `duration`, plus `split_axis`/`split_value` (NebKher's rift) and `named_color` | log |
| | `steps/cards.py:129` `SetCardInitiativeStep` | A T | `effect: "initiative_override"`, `card_id`, `value` | log |
| | `steps/effects.py:369` `ScheduleJourneyReturnStep` | A T | `effect_type: "immunity_enemy_actions"` | log |
| | `steps/effects.py:426` `ScheduleActionControlStep` | A T | `effect: "action_control"`, `controller_id`, `card_id` | log |
| MARKER_PLACED | `steps/markers.py:1019` `PlaceMarkerStep` | A T | `marker_type`, `value` | log |
| MARKER_REMOVED | `steps/markers.py:1054` `RemoveMarkerStep` | — | `marker_type` | log |
| GOLD_GAINED | `steps/combat.py:648` `DefeatUnitStep` | A | `amount`, `reason: "kill"` | **anim** (+N over A, `fe:src/components/board3d/anim/CombatEffects.tsx:156-160`), log (`reason` becomes text, `fe:src/utils/eventLogText.ts:102-109`) |
| | `steps/combat.py:668` `DefeatUnitStep` | A | `reason: "assist"` | anim, log |
| | `steps/combat.py:730` and `:961` | A | `reason: "minion_kill"` | anim, log |
| | `engine/effect_manager.py:70` `award_minion_defeat_bounties` | A T | `amount: 1`, `reason: "minion_defeat_bounty"` | anim, log |
| | `steps/cards.py:1521` `GainCoinsStep` | A | `reason: "effect"` | anim, log |
| | `steps/cards.py:1757` `StealCoinsStep` | A T | `reason: "steal"` | anim, log |
| | `server/ws.py:674`, `server/routes_games.py:595` (cheat) | A | `reason: "cheat"` | anim, log |
| GOLD_LOST | `steps/cards.py:1559` `LoseCoinsStep` | A T | `amount`, `owner_id`, `reason: "effect"` | log |
| ITEM_GAINED | `steps/cards.py:1703` `GainItemStep` | A | `stat_type`, `amount` | log |
| | `steps/cards.py:1192` `SwapItemCardStep` | A | `stat_type`, `amount`, `source_card_id` | log |
| | `steps/cards.py:2461` `ConvertCardToItemStep` | A | `stat_type`, `amount`, `source_card_id` | log |
| LIFE_COUNTER_CHANGED | `steps/combat.py:690` `DefeatUnitStep` | — | `team` (name), `change` (negative), `remaining` | **other** (flashes the team's bar, `fe:src/components/ui/PhaseBar.tsx:63-70`), log |
| | `steps/combat.py:2187` `SpendAdditionalLifeCounterStep` | T | the same + `reason: "additional_life_counter"` | other, log |
| | `steps/combat.py:2256` `RestoreSpentLifeCounterStep` | A | the same + `reason: "life_counter_restored"` | other, log |
| CARD_RETRIEVED | `steps/cards.py:1326` and `:1369` `RetrieveCardStep` | A | `card_id`, `card_name` | log |
| | `steps/cards.py:1415` `RetrieveUnresolvedCardStep` | A | `card_id`, `card_name`, `kept_card_id`, `source: "alternative_timelines"` | log |
| | `scripts/takahide_effects.py:713` | A | `card_id`, `source: "ready_for_war"` | log |
| CARD_SELECTED_FOR_GUESS | `steps/selection.py:1018` `GuessCardColorStep` (comes out **together** with the request) | A T | `attempt` | log |
| GUESSED_CARD_REVEALED | `steps/selection.py:1222` `RevealAndResolveGuessStep` | A T | `attempt`, `card_id`, `card_name`, `card_color`, `guessed_color`, `guess_correct` | log |
| CARD_REVEALED | `steps/cards.py:1626` `RevealHandCardStep` | A T | `owner_id`, `card_id`, `card_name`, `card_color`, `card_tier`, `tier_value` | log |
| SPELL_CAST | `steps/spells.py:127` `CastSpellStep` | A | `spell_id`, `owner_id`, `caster_id` | **other** (large card for 6 s, `fe:src/hooks/useSpellCastReveal.ts:28-44`), log |
| SPELL_REMOVED_FROM_SPELLBOOK | `steps/spells.py:310` `RemovePreparedSpellsStep` | A | `spell_id`, `owner_id`, `caster_id` | log |
| SPELLBOOK_PREPARED | `steps/spells.py:233` `PrepareSpellbookStep` | A | `returned_spell_ids`, `spellbook_count` | log |
| WISH_CAST_COUNT_CHANGED | `steps/spells.py:187` `WishSequenceStep` | A | `count`, `required` | log |
| RESOLVED_CARDS_SWAPPED | `steps/cards.py:1274` `SwapResolvedCardsStep` | A T | `card_a_id`, `card_b_id` | log |
| DECK_CARD_SWAPPED | `steps/cards.py:1073` `SwapWithDeckCardStep` | A | `outgoing_card_id`, `incoming_card_id`, `incoming_card_state`, `incoming_is_facedown` | log |
| | `scripts/takahide_effects.py:700` | A | `outgoing_card_id`, `incoming_card_id`, `source: "ready_for_war"` | log |
| MINION_PROTECTED | `steps/combat.py:927` | A T | `discarded_card_id`, `effect_id` | log |
| | `steps/combat.py:854` | A T | `sacrificed_token_id`, `effect_id` | log |
| TURN_ENDED | `steps/phases.py:147` `FinalizeHeroTurnStep` | A | — | log (turn separator) |
| GAME_OVER | `steps/combat.py:2309` `TriggerGameOverStep` | — | `winner`, `winner_type: "TEAM"\|"HERO"`, `condition` (`ANNIHILATION`, `LANE_PUSH`, `LAST_PUSH`, `WISH`, `A_FISTFUL_OF_COINS`, `override_life_counters`) | other, log |
| | `steps/combat.py:2204` `SpendAdditionalLifeCounterStep` | — | **another format:** `reason: "annihilation"`, `winning_team` (no `winner`; the log shows only "Game over") | log |
| TIMER_EXPIRED | `server/time_control.py:308` `_timer_event` (A = hero) | A | `clock_kind`, `automatic_action`, plus `request_id`, `selection`, `card_id`, `team`, `eligible_hero_ids` | log (`fe:src/utils/eventLogText.ts:330-351`) |
| MINE_TRIGGERED | `steps/movement.py:783` `TriggerMineStep` (T = mine) | A T F | `token_type`, `is_blast` | **anim** (ring at T, `fe:src/components/board3d/anim/CombatEffects.tsx:161-165`), log |
| HERO_LAUGHED | `steps/effects.py:818` `LaughStep` | A | — | log |
| TIE_BREAKER_FLIPPED | `steps/utility.py:61` `FlipTieBreakerCoinStep` | — | `tie_breaker_team`, `coin_face` | log |
| RUNES_PLACED | `steps/markers.py:1111` `PlaceRunesStep` | A | `rune_slots: {"1": "axe", ...}` | log |

The frontend's log keeps names. For that, it resolves `actor_id`, `target_id` and the keys `owner_id`, `caster_id`, `controller_id` and `owner_hero_id` against the new view and the previous one (`fe:src/utils/eventLogText.ts:25-67`). An id that disappears from the state in the same change (defeated minion) is still found in the previous view.

**Measured frequency** (random games; human play has more combat):

- Median of 0 events per mutation; maximum of 5 (3×3) and of 10 (5×5).
- In bytes, the median is the empty list (`[]`); the maximum was 1.4 KB per mutation.
- The most common types: `TURN_ENDED`, `UNIT_MOVED`, `TIE_BREAKER_FLIPPED`, `UNIT_PLACED`, `EFFECT_CREATED`.

## 6. Decision requests

### 6.1 Model and format

- **`InputRequest`** (`domain/input.py:154-180`): `id` (uuid hex), `request_type`, `player_id`, `prompt`, `options: [InputOption{id, text, metadata}]`, `can_skip`, `can_rollback`, `context`.
- **`player_id`** can be a hero, `"team:RED"`/`"team:BLUE"` or `"simultaneous"`.
- **On the wire** goes `to_dict()` (`:210-318`). The fixed keys are `request_id, type, prompt, player_id`.
  - `can_skip: true` and `can_rollback: true` only appear when true.
  - The `context` keys come in at the top level without overwriting (`:313-316`).
- **Option format by type:**

| Type | Options on the wire |
|---|---|
| `SELECT_UNIT`, `SELECT_UNIT_OR_TOKEN`, `SELECT_NUMBER`, `SELECT_CARD` | `valid_options: [value]` and `candidates` (copy). In `SELECT_NUMBER` and `SELECT_CARD`, also `options: [{id, text}]` if some label differs from the id |
| `SELECT_HEX` | `valid_options` and `valid_hexes`: `[{q,r,s}]` |
| `CHOOSE_RESPAWN` | `valid_hexes` (hexes) or `options: [id]`; the context's `valid_hexes` prevails |
| `CHOOSE_RESPAWN_HEX` | `valid_hexes` |
| `CONFIRM_PASSIVE` | `options: ["YES", "NO"]` (ids only) |
| `CHOOSE_ACTION`, `SELECT_OPTION`, `SELECT_CARD_OR_PASS` and the rest | `options: [{id, text, **metadata}]` |
| `CHOOSE_ACTOR` | `player_ids: [hero_id]` and `team` |
| `UPGRADE_PHASE` | `players: {hero_id: {remaining, options: [{color, tier, pair: [id, id], card_details: [Card.model_dump(), Card.model_dump()]}]}}` (`engine/steps/cards.py:2502-2515`, `:2577-2578`) |

- **Value of an option** (`selection_value`, `domain/input.py:140-151`):
  - hex: `{q,r,s}`;
  - `metadata.raw`, if any;
  - numeric id: integer;
  - otherwise, the id as text.
- **Hex option** created from `Hex`: `id = "hex_q_r_s"`, `text = "(q,r,s)"` (`:116-134`).
- **`disabled_options`** (Rust server only, no Python counterpart). With `GOA2_HUMAN_OFFER_FILTER` on, a human seat's request carries a top-level `disabled_options: [{value, reason}]` for the options the bot-only offer filter would have hidden: an attack, skill, spell or "choose one" mode with nothing to target, a copied action's fast travel with nowhere safe to go, the YES of an idle repeat. `value` is the option's value as in `valid_options` (`"ATTACK"`, `"YES"`, a card id, a mode number); the option stays in `options`, `valid_options` and `candidates`, so answering it is still accepted. `reason` is one of `NO_VALID_TARGET` (first mandatory choice has no candidate), `NO_EFFECT` (a skill that changes nothing on any answer), `NO_SAFE_DESTINATION` (fast travel) or `NOTHING_TO_REPEAT` (the repeat's YES). The key is absent when nothing is disabled, and always absent with the setting off and for bot seats. It never marks every option of a question (the player has to answer something), and a mark never depends on cards the seat cannot see.
- **Stable `request_id`.** While the step waits, the `request_id` does not change (`pending_request_id`, `engine/handler.py:85-89`). This field stays in the step and is saved with the game. An invalid answer or a new request generates another id.
- **Contradiction in the code.** The comment in `server/time_control.py:807-809` says the ids "are rebuilt when restoring the save". The handler reuses the saved id. In practice the id survives the restart; **I did not test it**.
- **Hanu's control.** When there is control, `player_id` becomes the controller and `context.controlled_hero_id` holds the controlled one (`engine/handler.py:90-94`).
- **`can_rollback`.** It is turned on by the session, not by the step (`engine/session.py:304`, `:178`).

### 6.2 Catalog (who asks for what)

Paths relative to `src/goa2/engine/steps/`.

| Step | Type | `player_id` | `can_skip` | Extra context |
|---|---|---|---|---|
| `SelectStep` (`selection.py:459`), the most used (540 constructions in the effects) | `SELECT_UNIT` \| `SELECT_HEX` \| `SELECT_CARD` \| `SELECT_NUMBER` \| `SELECT_UNIT_OR_TOKEN` \| `SELECT_OPTION`, depending on the target | who acts (or `prompt_player_id`) | `not is_mandatory` | — |
| `MultiSelectStep` (`selection.py:632`) | `SELECT_UNIT` | who acts | when it can already finish; finishes with `"DONE"` | — |
| `ChooseMinionRemovalStep` (`selection.py:737`) | `SELECT_UNIT` | `team:<loser>` | no | — |
| `AskConfirmationStep` (`selection.py:772`) | `SELECT_OPTION` | | no | — |
| `ResolveTieBreakerStep` (`selection.py:870`) | `CHOOSE_ACTOR` | `team:<color>` | no | `team` |
| `GuessCardColorStep` (`selection.py:1030`), `ChooseCardColorStep` (`:1076`), `ChooseRuneStep` (`:1140`) | `SELECT_OPTION` | | no | — |
| `ResolveCardStep` (`cards.py:922`) | `CHOOSE_ACTION`; options `{id: "ATTACK"..., text: "Primary: ATTACK (4)", type, value}` (`:768-830`) | the hero | no | — |
| `PerformPrimaryActionStep` (`cards.py:1895`), `PerformCardActionStep` (`cards.py:2133`) | `CHOOSE_ACTION` | | no | — |
| `RetrieveUnresolvedCardStep` (`cards.py:1432`) | `SELECT_CARD` | | no | — |
| `ResolveUpgradesStep` (`cards.py:2510`) | `UPGRADE_PHASE`; answer `{hero_id, card_id}` | `simultaneous` | no | `players` |
| `ConfirmResolutionStep` (`reactions.py:434`) | `CHOOSE_ACTION`, `"Confirm your action."`, option `CONFIRM` | the turn's owner | no | — |
| `ReactionWindowStep` (`reactions.py:241`) | `SELECT_CARD_OR_PASS`; options with `defense_value`, `base_defense` | the defender | no | `attack_value`, `minion_modifier`, `defense_needed` |
| `RespawnHeroStep` (`combat.py:1113`, `:1057`) | `CHOOSE_RESPAWN` / `CHOOSE_RESPAWN_HEX` | | no | `valid_hexes` |
| `RespawnMinionStep` (`combat.py:1185`), `RespawnMinionAtHexStep` (`:1395`, `:1481`), `ReturnMinionToZoneStep` (`:2143`, `team:<color>`) | `SELECT_HEX` | | no | — |
| `RespawnMinionAtHexStep._minion_request` (`combat.py:1312`) | `SELECT_OPTION` | | no | — |
| `CheckMinionProtectionStep` (`combat.py:887`) | `SELECT_CARD` | | **yes** | — |
| `OfferPassiveStep` (`effects.py:775`) | `CONFIRM_PASSIVE` | | no | `card_id`, `card_name` |
| `PlaceRunesStep` (`markers.py:1130`) | `SELECT_OPTION` | | no | — |
| `MinePathChoiceStep` (`movement.py:729`) | `SELECT_OPTION` | | no | — |
| `ResolveDisplacementStep` (`movement.py:1709`, `:1722`, `:1782`) | `SELECT_HEX` / `SELECT_UNIT` | `team:<color>` | no | `context_unit_id` (at `:1782`) |
| `ChooseActingPieceStep` (`pieces.py:83`), `RazzleMirroredPushStep` (`:309`, `:328` `SELECT_NUMBER`), `RemoveHeroPieceStep` (`:548`, skippable), `SpawnHeroPieceStep` (`:214` `SELECT_HEX`, skippable) | | | | — |
| `CastSpellStep` (`spells.py:62`), `RemovePreparedSpellsStep` (`:274`, skippable) | `SELECT_CARD`; options with `metadata.revealed_to_chooser` | | | — |
| `MayRepeatNTimesStep` (`utility.py:424`) | `SELECT_OPTION` | | no | — |

The types `NONE`, `ACTION_CHOICE`, `MOVEMENT_HEX`, `DEFENSE_CARD`, `TIE_BREAKER`, `SELECT_ALLY`, `FAST_TRAVEL_DESTINATION`, `SELECT_ENEMY` and `UPGRADE_CHOICE` exist in the enum (`domain/input.py:52-60`), but **no step emits them**. `ACTION_CHOICE` only appears as a comparison in `server/time_control.py:269`.

### 6.3 Answers

- WebSocket `{"type":"SUBMIT_INPUT", "request_id", "selection"}`.
- The `selection` is one of these:
  - id as text;
  - integer;
  - `{q,r,s}`;
  - `{hero_id, card_id}` (upgrade);
  - `null`;
  - the reserved texts `"SKIP"` (skip an optional) and `"DONE"` (finish a multiple selection) (`domain/input.py:26-27`).

  **`null` does not skip**: the step asks again.
- The server checks, before the engine (`server/errors.py`, `server/ws.py:410-418`):
  - whether it is the answerer's turn (`validate_input_turn`);
  - whether the answer to `CHOOSE_ACTOR` comes from a tied hero (only in `ludoroo-ai`);
  - in the simultaneous upgrade, whether the player answers for their own hero.

### 6.4 How the frontend shows it

- The type decides where the choice happens (`fe:src/components/pages/GameView.tsx:71-86`, `:465-514`):

| Where | Types |
|---|---|
| on the board | `SELECT_HEX`, `SELECT_UNIT`, `SELECT_UNIT_OR_TOKEN`, `CHOOSE_RESPAWN_HEX` |
| in the choice panel | `CHOOSE_ACTION`, `SELECT_OPTION`, `SELECT_NUMBER`, `CONFIRM_PASSIVE`, `CHOOSE_ACTOR`, `CHOOSE_RESPAWN` |
| on the cards | `SELECT_CARD`, `SELECT_CARD_OR_PASS` (defense, with `defense_needed`, `attack_value` and `minion_modifier`, `:669-713`) |
| its own screen | `UPGRADE_PHASE` |

- **Is it my turn?** Yes if `player_id` is your hero or `team:<your team>` (`:465-469`). The undo button and the `u` shortcut appear with `can_rollback` (`:820-821`, `:1197-1249`).
- **Dependence on text.** The frontend recognizes requests by their text (`fe:src/utils/direction.ts:26-31`, `fe:src/utils/realitySplit.ts:13-28`):
  - `SELECT_NUMBER` with "direction" in the prompt and 6 options `"0".."5"` becomes arrows;
  - `SELECT_NUMBER` with "line of spaces" in the prompt and 3 options whose text has `q-axis`, `r-axis` or `s-axis` becomes lines on the board.
- **Units off the board.** A `SELECT_UNIT` whose units are all off the board becomes a list (`fe:src/utils/offBoardUnitChoice.ts:11-50`).

## 7. Going back in the game: undo and rewind

The frontend has two different functions. Neither keeps a list of states.

### 7.1 Undo (`ROLLBACK`)

- **Message.** WebSocket `{"type":"ROLLBACK"}` (`fe:src/hooks/useGameSocket.ts:441-444`). There is also `POST /games/{id}/rollback`, which the frontend does not use.
- **Who can.** Only whoever answers the current request (`ManagedGame.current_responder`, `server/registry.py:75-90`), and only if the request came with `can_rollback` (`server/ws.py:615-638`).
- **How far.** Up to the "anchor": the **first actionable request of the turn's owner** in the current stretch (`engine/session.py:212-304`). The anchor falls:
  - when a request arrives for another player (defense, for example), which is a stretch boundary;
  - when something hidden is revealed: a mine triggered (`engine/steps/movement.py:804`), a guess reveal (`engine/steps/selection.py:1204`), a revealed card (`engine/steps/cards.py:1611`);
  - when the turn's owner changes.

  An automatic choice by timeout (`server/time_control.py:427`) or by a bot (`server/bots.py:393`) **freezes** the undo until the end of the resolution.
- **What it restores.** The snapshot's state. The clock stays as it is: going back does not give time back (`engine/session.py:165-170`). The snapshot stays, so that it is possible to go back again. It generates the record `{"type":"rollback"}` in the replay log.
- **What it keeps.** **One** snapshot per game (`GameSession._rollback_snapshot`). It is the state as JSON without the board, clock and time configuration (`engine/session.py:183-196`).
  - It goes whole into the save (`engine/persistence.py:59-60`).
  - It disappears when the turn ends (`:245-248`).
  - Measured: median of 114 KB (3×3) and 191 KB (5×5) as JSON. In Python's memory it is a dictionary, much bigger than that.
- **The confirm request.** At the end of each hero action the engine stacks `ConfirmResolutionStep` (`engine/phases.py:440`, `engine/steps/selection.py:897`). It asks `"Confirm your action."` with the option `CONFIRM` (`engine/steps/reactions.py:405-440`). That is where the whole action is undone.
  - It skips by itself if the undo is frozen or if a boundary dropped the anchor.
  - **With the snapshots off, Python keeps the request.** The bot uses `create_rollback_snapshots=False`, and the session still handles anchors and boundaries, it just does not take the snapshot (`engine/session.py:295-302`).

  That is, turning off the undo in Rust **cannot** remove the "Confirm": the bot answers it and the rules parity check compares that request.

### 7.2 Rewind (go back by vote)

- **In the frontend.** "Rewind" tab of the overrides panel (`fe:src/components/ui/OverridePanel.tsx:884-915`). It lists `GET /games/{id}/overrides/history`. Clicking a decision sends `PROPOSE_OVERRIDE {family:"rewind", to:<index>}`. This means "go back to the moment **before** that decision". The lines already undone by an earlier rewind go gray (`superseded`), and the `ov_rewind` record cannot be chosen.
- **Vote** (`server/overrides.py:79-147`):
  - One proposal at a time.
  - The players **connected** at the moment of the proposal vote. The proposer counts as yes.
  - It passes with more than half.
  - It expires in 120 s (`GOA2_OVERRIDE_TIMEOUT_SECONDS`) and expires as rejected (`server/ws.py:819-835`).
  - The clock pauses while the proposal is open (`:867`).
- **Who and how far.**
  - Any connected player proposes.
  - The target is any index from `0` to `len(decisions)` of the log (`server/ws.py:861-865`).
  - `0` goes back to the start of the game.
- **How it applies** (`server/ws.py:757-771`, `server/replay.py:640-652`):
  1. Reads the replay log **from disk**.
  2. Rebuilds the game from scratch: the header's seed and the "effective" decisions up to `to`. An earlier `ov_rewind` counts as a cursor move (`effective_indices`, `:452-468`).
  3. This runs in a **separate process** (`run_heavy`, pool of 3 processes, `server/workers.py:42-102`).
  4. Swaps the whole `GameSession`.
  5. Appends `{"type":"ov_rewind", "to", "voters"}` to the log. The log is **never cut**.
  6. Sends `OVERRIDE_RESOLVED` and a `STATE_UPDATE` with no events.
- **What it keeps.** Nothing besides the replay log. There are no snapshots for the rewind. The log lives in three places:
  - in the file `data/replays/<id>.jsonl` (one line per decision, appended on each move, no `fsync`, `server/replay.py:222-231`);
  - in a copy in memory (`ReplayRecorder.records`, `:180-188`);
  - in a copy inside each save (`engine/persistence.py:63-64`).
- **How much it grows.**
  - A decision is about 80 bytes of JSON. The random game of 2,894 decisions came to about 228 KB.
  - Human games cited in the code have from 249 to 703 decisions (`server/shares.py:20-31`), that is, 20 to 60 KB.
  - The file lasts 30 days (`GOA2_REPLAY_TTL_DAYS`) and survives the end of the game.
- **How much it costs.** CPU. On the Raspberry, rebuilding costs 0.82 s to build the empty session plus 18.4 ms per decision: about 5.4 s for 249 decisions (`server/shares.py:31-35`). In memory, one whole extra Python process while it rebuilds.
- **Dependencies.** The rewind only works with the replay log on (without a log: rejected with `no_replay`, `server/ws.py:758-761`) and with an engine that is deterministic from the seed. The log includes records that the rebuild has to reproduce:
  - `rollback`, which requires the undo mechanism during the rebuild;
  - `timer_timeout` and `input` with `"automatic": true`, which freeze the undo (`server/replay.py:753-834`).
- **Finding.** `build_session_from_setup` zeroes the clock (`server/replay.py:443-448`). So, after a live rewind in a timed game, the new session is left **without a clock**. Nothing in the rewind path restores it (`server/ws.py:764-771`). The tests compare the state excluding `clock` (`tests/server/test_override_replay.py:91-92`). **Unconfirmed** whether this is intentional.

### 7.3 Other functions that read the replay log

- the decision history (`server/routes_overrides.py:100-137`), which reads the file on each call;
- the decision index in the bug report (`server/routes_bug_reports.py:47`);
- the background replay check at the end of the game (`server/result_logging.py:25`);
- the administrator viewer (`server/routes_replays.py`, with a cache of 8 cursors);
- sharing (`server/share_bake.py`). Sharing rebuilds the whole game in a separate process and writes brotli groups in `data/shares/<token>/`.

## 8. Game life cycle on the server

- **Creation.**
  - By `POST /games` or by the draft's last `claim`.
  - The seed is `int(uuid4().hex, 16)`, of **128 bits**. The `game_id` is the beginning of the same uuid, 12 hexadecimal characters (`server/routes_games.py:102-104`).
  - The draft passes the first team's coin (`tie_breaker_team=state.first_team`, `server/routes_draft.py:123`).
  - Creation writes the save, the replay header and the text log.
- **Lobby and hero choice.**
  - In the draft, the choice is made through REST, with a read-only WebSocket.
  - In manual creation, the form itself (`fe:src/components/pages/CreateGame.tsx`).
  - Slots and starting positions: in round 1, turn 1, in PLANNING, each hero with no card can move the piece or swap with a teammate by request and acceptance (`engine/starting_positions.py`). Only the accepted change goes into the replay (`server/ws.py:543-544`).
- **Start.**
  - With no time control, the game is born already in PLANNING.
  - With time control, the clock waits for everyone to give `SET_READY` (`WAITING_FOR_PLAYERS`, `server/time_control.py:85-137`).
  - Two shared rounds in a row with no human decision suspend the game for inactivity (`automatic_turn_limit`, default 2, `domain/time_control.py:31`).
- **Live bots** (only `ludoroo-ai`; the `master` frontend does not create them; `server/bots.py`):
  - One task per game.
  - The bot computes on a copy of the state, outside the locks, in a thread or in a search process.
  - Applies through the same session, saves and sends `STATE_UPDATE` to everyone.
  - Waits 0.5 s between moves when there is a human at the table (`:83`, `:427-435`).
  - Answers ready automatically (`:1043-1080`).
- **End.** `phase = GAME_OVER`, `winner` in the `STATE_UPDATE` and in the `ACTION_RESULT`. The replay is checked in the background (`server/result_logging.py:22-25`).
- **Persistence.**
  - **There is no database.**
  - After **every** mutation, the server writes the whole JSON atomically to `data/games/<id>.json` (`server/registry.py:220-246`, `engine/persistence.py:29-85`). The file carries: state with the step stack, tokens, names, the undo snapshot, the replay log and the bots' specifications. It is 197 to 283 KB.
  - It also writes the replay log (section 7.2) and the text log plus JSON in `logs/games/<id>.log/.json` (`server/game_logger.py`).
  - Draft: memory only (`server/draft_registry.py:32-79`).
- **Restart.**
  - Reloads all the unfinished games. Each pending request is rebuilt by running the stack (`engine/persistence.py:117-131`).
  - Finished ones stay on disk until someone accesses them (`server/registry.py:248-281`).
  - Deadlines are resumed without charging the time the server was down (`server/time_control.py:796-819`).
  - Open override proposals are lost (`server/registry.py:57-62`).
- **Cleanup** (`server/app.py:45-89`, `server/registry.py:26-27`):

| What | When |
|---|---|
| game nobody joined | deleted after 24 h; sweep every 5 min |
| game with no change | deleted after 5 days of the save's `mtime` (`GOA2_GAME_TTL_DAYS`); sweep every hour |
| finished and idle game | leaves memory after 1 h |
| replay | deleted after 30 days, except those tied to an open report or to a share |
| draft | is **never** removed from memory: `DraftRegistry.remove` has no caller |

- **Several games and concurrency.**
  - A single process, a single event loop, for all the games.
  - The engine runs **inside the loop**, under the game's lock. The code notes about 17 ms per change (`server/workers.py:10`). During that time, the other tables wait.
  - Work of seconds goes to the pool of 3 processes: rewind and sharing.
  - There is no cap on simultaneous games besides 5 creations per hour per IP.
  - The registry looks up a token by walking all the games (`server/registry.py:183-200`).

## 9. Functions only the frontend uses (candidates for the on/off switch)

Training runs through the engine and the bot and uses none of these (the bot uses `GameSession(..., create_rollback_snapshots=False)`, `automata/harness/game_runner.py`). The exception is the per-player view, which **the bot also uses** (`automata/observation/projector.py:100`). It stays always on.

| Function | What it keeps | Cost per game in Python |
|---|---|---|
| Undo (snapshot) | 1 state | 114-191 KB of JSON, plus the dictionary in memory; repeated in the save |
| Replay log | 1 line per decision (file + memory + save) | about 80 B per decision; enables rewind, history, sharing and bug report |
| Rewind by vote | nothing; rebuilds from the log | seconds of CPU and a process while it rebuilds |
| Overrides (patch, unstick, pause, reveal_player) | the open proposal, in memory | small; the schema is fixed |
| Text and JSON log (`GameLogger`) | **a list in memory with everything**: events, whole requests, times, connections. The JSON is written at the end of the game (`server/game_logger.py:254-277`) | grows with no cap during the game; each upgrade request goes in whole (up to 42 KB in 5×5) |
| Save on every mutation | file of 197-283 KB | one disk write per move (SD card on the Pi) |
| Clock and deadlines | clock state, one task per game | small |
| Spectator | 1 token and unlimited sockets | one more view per send |
| PING and pointer | nothing | relay |
| Names, bug report, sharing, draft | files and memory | small; draft grows with no cap |
| Replay check at the end | nothing | rebuilds the whole game in the background |

## 10. Differences ludoroo-ai × main (`0f9f937`) that affect the frontend

The diff of `server/` and of `domain/views.py`, `domain/events.py`, `server/visibility.py` and `domain/input.py` is small (`git diff upstream/main ludoroo-ai`). **The REST API and the WebSocket that the frontend uses have the same format.** The differences:

1. **`CHOOSE_ACTOR`: only the tied ones answer** (`server/errors.py:75-86`, `server/ws.py:413`, `server/routes_games.py:468`). The effects on the frontend:
   - the request still goes to `team:COLOR`;
   - the frontend still shows the choice to the whole team (`fe:src/components/pages/GameView.tsx:465-469`);
   - a teammate outside the tie who answers receives `ERROR` "not your turn".

   It is item 1 of `docs/diferencas-de-regra.md`.
2. **NebKher laughs without asking.** The `CONFIRM_PASSIVE` "Laugh diabolically?" ceases to exist (`engine/steps/effects.py:789-824`). Item 3.
3. **Charges and rules version 12** (`domain/rules_version.py`): the charge's anchor has to be targetable. Item 2. New games are born with `rules_version` 12 in the replay.
4. **Shorter menus** (items 4 to 9). The engine rehearses each option (`engine/probe.py`, new) and does not offer:
   - an attack or skill with no target;
   - a spell with no effect;
   - "repeat?" with nothing to repeat;
   - a "choose one" mode with no target;
   - fast travel with no destination.

   The frontend only sees fewer options.
5. **A redone minion respawn asks for the minion again** (item 10).
6. **`revealed_to_chooser` on the spell options** (item 11). It is one more key in `metadata`. Since `SELECT_CARD` only sends `{id, text}`, this key does not reach the frontend (`domain/input.py:247-250`).
7. **The mines path accepts a number** (item 12). For a client that sends text, nothing changes.
8. **Server only, invisible to the frontend:**
   - `bots` in `POST /games`;
   - `bot_specs` in the save;
   - `"automatic": true` in the bot's input record;
   - bots ready automatically;
   - warm-up of the search pool at start (`server/app.py:110-116`);
   - the server imports `automata`;
   - `Hex`, `Card` and `Token` faster to copy.
9. **Memory.** The `ludoroo-ai` measured here takes 123 MB just to import the server (x86-64). Measured with `rss.py` in the temporary directory. `main` was not measured.

## 11. What the Rust server needs to have

### 11.1 Objective list

1. **REST routes of section 2.1, with the same paths, bodies, codes and the `{"detail": ...}` format of the errors.** Also:
   - the 429 with `Retry-After`;
   - the 201s on creations;
   - the 204 on the `DELETE`s;
   - the administration routes behind a token.

   The routes of 2.2 only if some other client needs them. The training bot does not use REST.
2. **WebSocket `/games/{id}/ws?token=`:**
   - closes 4001, 4002, 4003 and 4004, with the same semantics;
   - one socket per player token, with replacement;
   - unlimited spectators;
   - initial `STATE_UPDATE` with no events.
3. **All the messages of sections 3.2 and 3.3, with the same field names.** Includes the echo of `client_action_id` (with the format validation) and the rate limits of `PING`/`POINTER`.
4. **The order of section 3.4:** response to the author, author's `STATE_UPDATE`, then the others'. All from the same state, and the clock events in front.
5. **Identical `build_view`** (section 4), per recipient. Includes `card_reveal`, `is_passable` and `is_facedown` of the tokens, which the frontend does not read but the bot and the parity check ask for. The clock is extrapolated to the instant of sending.
6. **Identical `input_request_for_viewer`, `awaiting_input_hero_ids` and `events_for_viewer`** (sections 4 and 5.3).
7. **The engine emits the 38 event types complete and in the order of section 5.4**, with the same emission rules (section 5.2).
8. **Identical `InputRequest.to_dict`** (section 6.1). Includes:
   - the context keys at the top level;
   - the `hex_q_r_s` ids;
   - the integers in the `valid_options` of a number;
   - `card_details` as the full `model_dump` of Python's card;
   - the **prompt and option texts** equal to Python's.
9. **Stable `request_id` while the step waits**, and another id after an invalid answer.
10. **Undo with the same anchors, boundaries and freezes.** The "Confirm your action." stays even with the snapshot off.
11. **Rewind from the log** (if on), with the `ov_rewind` record and `effective_indices`. Requires an engine that is deterministic from the 128-bit seed.
12. **Clock:**
    - ready and suspension;
    - pause by vote;
    - deadlines with an automatic choice: `HOLD`, then `SKIP`, then `PASS`, otherwise a draw (`server/time_control.py:266-285`);
    - `TIMER_EXPIRED` events;
    - not charging the processing time (`stop_clock_for_accepted_decision`).
13. **Overrides.** The 19 operations. `/overrides/schema` needs a JSON Schema with `properties[*].type` or `anyOf` and `required`, because the frontend builds the form from it. The simplest is to serve the JSON that Python generates today.
14. **Draft** with the same `DraftView` and the read-only WebSocket.
15. **Persistence that survives a restart.** The format may be different: the frontend does not read the save. Plus TTL cleanup and 5 creations per hour per IP.
16. **Periodic WebSocket ping** and, preferably, `permessage-deflate`, as uvicorn does by default (**unconfirmed** in production).

### 11.2 Serialization risks

- **Field names and enums as text.** The exact text holds everywhere. The domain enums mix upper case (`"PLANNING"`, `"ATTACK"`, `"RED"`) and lower case (tokens: `"smoke_bomb"`, `"mine_blast"`; runes: `"axe"`; effect types: `"topology_split"`, `"immunity_enemy_actions"`). The frontend compares some literals:
  - `TOPOLOGY_EFFECT_TYPES` (`fe:src/utils/realitySplit.ts:6`);
  - `outcome === "BLOCKED"`;
  - `meta.team === "RED"`;
  - `GOLD_REASONS`.
- **Ids.**
  - Entities: `"{prefix}_{counter}"`, with a **single counter** for all (`domain/state.py:305-312`): `minion_36`, `mine_12`, `smoke_bomb_40`, effects `eff_e_57`.
  - Heroes: `hero_<name>`.
  - Cards: fixed ids from the data.
  - Since the replay log's selections keep these ids, rebuilding a log requires creating the entities **in the same order**. For Rust's own logs it is enough to be consistent. For Python's logs, the same order is needed.
- **Object keys that look numeric.**
  - `rune_slots` uses `"1".."4"`.
  - `tiles` uses `"q_r_s"`, which may start with `-`.
  - A JS object puts the keys that look like integers first. The frontend's iteration order is then not the JSON's in these cases, but that already happens with Python.
  - In the other objects, keeping Python's order is the safe choice: the frontend iterates `Object.values(view.teams)` and `Object.values(board.tiles)`.
- **`null` × absent.** Both cases exist:
  - keys always present with `null`: the events and most of the view;
  - keys omitted when false: `input_request`, `winner` and `hero_names` in the `STATE_UPDATE`; `can_skip` and `can_rollback` in the request.

  The frontend accepts absent in almost everything (`?? null`, `?? []`). Even so, copying the pattern avoids surprises.
- **Numbers.**
  - `expires_at` and `created_at` are floats in seconds.
  - The clock uses integers in milliseconds.
  - The pointer's `x` and `z` are floats relayed as they are.
  - The seed has 128 bits. It appears in `ReplaySummary.seed` (`fe:src/api/replay.ts:20`) and fits neither in a `u64` nor in an exact JS number. This loss of precision in JS already happens today.
- **Texts with a regex in the frontend:**
  - prompts with "direction" and "line of spaces";
  - options with "q-axis";
  - `"Confirm your action."`.

  The 580 effects define their own prompts. They need to be copied to the letter.
- **Message size.**
  - View of 90 to 130 KB per recipient.
  - Unfiltered upgrade request of up to 42 KB in 5×5. Filtered per recipient, it is smaller.
  - The frontend imposes no limit.
  - uvicorn accepts up to 16 MiB of input by default. The client's messages are small.

### 11.3 Memory on the 1 GB Raspberry Pi 4

Measured in Python, on x86-64:

- **Process.** 123 MB just to import the server (`ludoroo-ai`); plus about 1.1 MB per freshly created 5×5 game, with no snapshot or logs.
- **Process pool.** It is created with `spawn`, and each process reimports the engine. From the number above, about 100 MB each. With 3 processes, **about 300 MB** (estimate, not measured). On the 1 GB Pi, this is the largest fixed weight of today's server.

Where Rust spends memory per game:

| Item | Python today | Rust |
|---|---|---|
| State | 197-283 KB as JSON; much more as objects | a compact structure |
| Undo snapshot | 1 state | 1 copy of the state; zero if off |
| Replay log in memory | grows per decision | may stay only in the file, or be turned off |
| `GameLogger.events` | grows **with no cap** until the end of the game | limit or turn off |
| Drafts | never leave memory | give a TTL |
| Sending | builds **all** the messages before sending: 10 players × ~110 KB = ~1.1 MB per send, plus 1 copy for spectators (`server/ws.py:306-323`) | serialize the board once and splice it into the views; send one at a time; or limit simultaneous sends |
| Socket buffers | per connection | limit what stays queued for a slow socket; Python does not limit (**unconfirmed**) |

Global cap: today only 5 creations per hour per IP and the TTLs. For "zero memory overflow", Rust needs an explicit cap:

- on loaded games;
- on spectators per game;
- on drafts.

The separate process for rewind and sharing can become a low-priority thread, with the same copy of the engine.

## 12. Unconfirmed

- The uvicorn and Cloudflare configuration in production: WebSocket ping, `permessage-deflate`, idle connection time.
- Whether the `request_id` survives the restart. The code says yes (`engine/handler.py:85-89`); the comment in `server/time_control.py:807-809` says no. I did not test it.
- Whether the loss of the clock after the rewind (section 7.2) is intentional.
- The real weight, on the Pi, of each process of the pool and of `ludoroo-ai`'s search pool.
- Which server production runs today. According to the root `CLAUDE.md` it is Pedro's `main`, on a Raspberry behind a Cloudflare tunnel (`fe:worker/index.ts:1-5`). The exact commit in production is not in this code.
