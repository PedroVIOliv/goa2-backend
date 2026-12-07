# Contrato do frontend com o backend

**v1 · 07/12/2026**: primeira versão (REST, WebSocket, visão, eventos, pedidos, voltar a partida, ciclo de vida, ludoroo-ai × main, requisitos do servidor Rust).

## Fontes e como ler

- **Frontend:** `goa2-frontend`, ramo `master`, commit `973340e` (24/10/2026). A cópia local foi atualizada em 07/12 com `fetch` do `master` e continua nesse commit. Caminhos do frontend começam com `fe:` e são relativos à raiz do repositório (`fe:src/hooks/useGameSocket.ts:170`). Não há `CLAUDE.md` no frontend `master`.
- **Backend de referência (o que o Rust substitui):** `goa2-backend`, ramo `ludoroo-ai`, commit `dc95744`. Caminhos sem prefixo são relativos a `src/goa2/` dessa árvore (`server/ws.py:895`).
- **Backend main (produção):** o checkout local `/var/www/html/goa2/goa2-backend` está em `14dfefc` (10/09), **atrasado**. O `main` real do repositório original (`PedroVIOliv/goa2-backend`) é `0f9f937` (01/11), conferido com `git ls-remote` em 07/12. Comparei contra `0f9f937`. Ele é exatamente o ponto de partida da `ludoroo-ai` (`merge-base` = `0f9f937`).
- O backend tem um guia próprio, `docs/CLIENT_INTEGRATION_GUIDE.md` (2.353 linhas). Usei como pista. Tudo abaixo foi conferido no código.
- **Medidas:** feitas com o Python de referência em partidas aleatórias. O script fica em `/home/jonathan/.claude/jobs/fb16804f/tmp/contrato-frontend/measure.py`. Valores em bytes de JSON compacto (`pydantic_core.to_json`, o mesmo serializador do servidor, `server/ws.py:252`).
- O que não consegui confirmar no código está marcado **não confirmado**.

## Resumo: o que muda o desenho do Rust

1. **O frontend fala com o jogo só pelo WebSocket.** Do REST de jogo ele usa só criar partida, link de espectador, compartilhar replay, histórico de decisões e relatório de bug. As rotas REST de jogada (`/cards`, `/input`, `/rollback`...) existem, mas o frontend não chama nenhuma (seção 2).
2. **Cada mudança gera uma `STATE_UPDATE` com a visão inteira, para cada destinatário.** A visão tem de 90 a 130 KB, e 73 KB dela são o tabuleiro, que é quase todo fixo. O frontend troca a visão inteira a cada mensagem (`fe:src/hooks/useGameSocket.ts:208`), então o tabuleiro tem de ir sempre (seção 4).
3. **Os eventos são o que o frontend anima e escreve no log.** Ele lê `event_type`, `actor_id`, `target_id`, `from_hex`, `to_hex` e chaves de `metadata` por tipo. Os 38 tipos e as 70 construções estão catalogados na seção 5. Para o motor isso quer dizer:
   - cada passo tem de produzir o evento completo, não só "houve evento";
   - na mesma ordem, inclusive os de passos que abortaram;
   - inclusive o evento que sai junto com um pedido de decisão (`CARD_SELECTED_FOR_GUESS`).
4. **A visão por jogador e o filtro de eventos são regra de informação oculta.** Os dois rodam sobre o estado **depois** da mudança. O filtro de eventos troca por `null` qualquer texto do `metadata` que seja o id de uma carta escondida do destinatário (seção 5.3). O Rust precisa do mesmo filtro, ou de eventos que já saiam com a visibilidade marcada.
5. **Os pedidos de decisão têm um formato por tipo** (`InputRequest.to_dict`, `domain/input.py:210`). As chaves de contexto de cada passo viram chaves de topo. O frontend reconhece dois pedidos pelo **texto do prompt** (`direction` e `line of spaces`), então os textos fazem parte do contrato (seção 6).
6. **Há dois "voltar":**
   - o **desfazer** (`ROLLBACK`): uma foto do estado por partida, só durante a vez de quem age;
   - o **voltar a partida** (`rewind`, por votação): refaz a partida da semente e do log de decisões.

   Nenhum dos dois guarda uma lista de estados. O rewind exige log de decisões e motor determinístico. Desligar o desfazer não pode tirar o pedido "Confirm your action.", que o Python mantém mesmo sem foto (seção 7).
7. **Entre a ludoroo-ai e o main, o frontend só nota 3 regras e 7 cortes de menu.** São os itens de `docs/diferencas-de-regra.md`. O formato das mensagens não muda (seção 10).

## 1. Transporte

- O navegador chama tudo em `/api/...` na mesma origem do app. O Worker do Cloudflare (`fe:worker/index.ts:20-75`) faz o seguinte:
  - tira o prefixo `/api` e repassa ao `BACKEND_ORIGIN`;
  - repassa o pedido de upgrade do WebSocket intacto (`/games/{id}/ws`) e devolve a resposta 101 como veio;
  - acrescenta `CF-Access-Client-Id`/`Secret` quando configurado;
  - descarta `Set-Cookie`;
  - reescreve no `Location` qualquer cabeçalho que cite o backend.
- `VITE_API_URL` tem `/api` como padrão (`fe:src/api/rest.ts:6`). A URL do WebSocket é montada com `ws(s)://<host>/api/games/{id}/ws?token=<token>` (`fe:src/hooks/useGameSocket.ts:156-168`).
- O backend não precisa de CORS atrás do Worker. Ele ainda aceita `GOA2_CORS_ORIGINS` e `GOA2_CORS_ORIGIN_REGEX` (`server/app.py:186-200`).
- **Não confirmado:** a configuração de produção do uvicorn (o repositório não tem `docker-compose` nem `Dockerfile`). Os padrões do uvicorn `[standard]` são:
  - ping de WebSocket a cada 20 s;
  - `permessage-deflate` ligado.

  Os dois importam para o Cloudflare (conexão ociosa) e para a banda.

## 2. REST

Erros saem como `{"detail": "<texto>"}`. As exceções de domínio têm status fixo (`server/app.py:202-229`):

| Exceção | Status |
|---|---|
| `GameNotFoundError` | 404 |
| `AlreadyCommittedError` | 409 |
| `CardNotInHandError` | 404 |
| `InvalidPhaseError` | 409 |
| `NotYourTurnError` | 403 |
| `DraftError` | o status próprio |
| `ValueError` | 400 |

A validação do corpo dá 422 do FastAPI, com `detail` em lista. O frontend aceita `detail` de qualquer forma e cai num texto genérico (`fe:src/api/rest.ts:59-61`, `fe:src/api/bugReports.ts:38-40`).

**Autenticação.** `Authorization: Bearer <token>` (`server/auth.py:27-49`):

| Situação | Status |
|---|---|
| Sem cabeçalho | 401 `"Missing or invalid Authorization header"` |
| Token desconhecido | 401 `"Invalid token"` |
| Token de outra partida | 403 `"Token does not match this game"` |

O token é um `uuid4().hex` (32 caracteres hexadecimais) por herói, mais um de espectador por partida (`server/registry.py:113-121`).

### 2.1 Endpoints que o frontend `master` chama

| Método e caminho | Corpo / parâmetros | Resposta | Erros relevantes | Quem chama no frontend | Backend |
|---|---|---|---|---|---|
| `GET /heroes/metadata?include_playtest=true\|false` | — | `[{"id": "<nome do herói>", "difficulty_stars": int}]`, na ordem da tabela de estrelas; playtest no fim | — | `fe:src/components/pages/CreateGame.tsx:44` | `server/routes_heroes.py:18-20`, `data/heroes/registry.py:121-141` |
| `POST /games` | `{map_name, red_heroes:[nome], blue_heroes:[nome], cheats_enabled, game_type:"QUICK"\|"LONG", time_control: TimeControlConfig\|null, player_names:{nome do herói: nome do jogador}}` (`fe:src/api/rest.ts:35-63`) | 201 `{game_id, player_tokens:[{hero_id, token}], spectator_token}` | 400 (tipo de partida, herói inválido), 404 (mapa), 429 com `Retry-After` (5 criações por hora por IP, somando partidas e drafts, `server/rate_limit.py:13`, `:87-104`) | `fe:src/components/pages/CreateGame.tsx:102` | `server/routes_games.py:91-164` |
| `GET /games/{id}/spectator-token` | Bearer de jogador ou espectador | `{game_id, spectator_token}` | 401/403/404 | `fe:src/components/ui/ShareLinksPanel.tsx:76` | `server/routes_games.py:214-227` |
| `POST /games/{id}/share` | Bearer de jogador | 201 `{token, url:"/shared/<token>"}` | 403 (espectador), 404 (sem replay), 409 (partida sem vencedor) | `fe:src/components/ui/ReplayShareButton.tsx:45` | `server/routes_games.py:230-247`, `server/share_mint.py` |
| `GET /games/{id}/overrides/history` | Bearer | `{total, decisions:[{index, type, round, turn, hero_id, label, superseded}]}`; o `label` esconde carta virada | 404 | `fe:src/components/ui/OverridePanel.tsx:864` | `server/routes_overrides.py:100-137` |
| `GET /overrides/schema` | — | `{ops:[{name, family:"patch"\|"unstick", label, description, args_schema:<JSON Schema do Pydantic>}]}`, 19 operações, ordem (family, name) | — | `fe:src/components/ui/OverridePanel.tsx:664` (monta formulário de `args_schema.properties[*].type/anyOf` e `required`, `:681-710`) | `server/routes_overrides.py:25-43`, `engine/overrides.py:162-812` |
| `POST /games/{id}/bug-reports` | Bearer; `{title (1-120), description (até 4000)}` | 201 `{id, game_id, title, description, reporter_hero, decision_index, round, turn, status, created_at, resolved_at}` | 429 (limite por partida) | `fe:src/components/ui/BugReportModal.tsx:41` | `server/routes_bug_reports.py:28-51` |
| `GET /drafts/modes` | — | `[{name, description}]` | — | `fe:src/components/draft/LobbyPhase.tsx:58` | `server/routes_draft.py:159-161` |
| `GET /drafts/maps` | — | `[nome do mapa]` | — | `fe:src/components/draft/LobbyPhase.tsx:61`, `fe:src/components/pages/CreateGame.tsx:48` | `server/routes_draft.py:164-167` |
| `POST /drafts` | `{host_name, map_name?, game_type?, draft_mode?, cheats_enabled?, max_hero_stars?, time_control?}` | 201 `{draft_id, player_id:"p1", player_token, spectator_token}` | 400, 404 (mapa), 429 | `fe:src/components/pages/DraftCreate.tsx:26` | `server/routes_draft.py:170-202` |
| `POST /drafts/{id}/join` | `{display_name}` (cortado em 20 caracteres) | `{draft_id, player_id, player_token}` | — | `fe:src/components/draft/JoinScreen.tsx:21` | `server/routes_draft.py:240-249` |
| `GET /drafts/{id}` | Bearer do draft | `DraftView = {draft, you, game_id, game_token}` | — | `fe:src/components/pages/DraftLobby.tsx:38` | `server/routes_draft.py:252-257` |
| `PATCH /drafts/{id}/settings` | Bearer do anfitrião; campos opcionais (`time_control: null` explícito desliga) | `DraftView` | 400, 403 | `fe:src/components/draft/LobbyPhase.tsx:79` | `server/routes_draft.py:205-237` |
| `POST /drafts/{id}/team` · `/leave-team` · `/randomize-teams` · `/captain` · `/start` · `/action` · `/claim` | `{team}` · — · — · `{player_id}` · — · `{hero}` · `{hero}` | `DraftView` | 400, 403 | `fe:src/components/draft/LobbyPhase.tsx:131-376`, `fe:src/components/draft/DraftingPhase.tsx:51`, `fe:src/components/draft/ClaimingPhase.tsx:36` | `server/routes_draft.py:260-381` |
| `GET /shared/{token}` | — | `{setup, decisions}` | 404 | `fe:src/api/replay.ts:191` (`ReplayViewer`) | `server/routes_shares.py:61-65` |
| `GET /shared/{token}/state?decision=N` | — | grupo `{start, keyframe:{view, position, winner}, patches:[[RFC 6902]]}` em brotli (ou gzip, compartilhamentos antigos) | 404, 500 | `fe:src/api/replay.ts:214` | `server/routes_shares.py:68-130` |

O `claim` que completa o draft cria a partida dentro do pedido. O `DraftView` passa a trazer `game_id`, e o `game_token` de cada jogador vem de `md.player_game_tokens` (`server/routes_draft.py:107-153`, `server/draft_ws.py:22-37`).

**Rotas de administração** (só existem com `GOA2_REPLAY_API` ou `GOA2_ADMIN_TOKEN`; Bearer de administrador; `server/admin.py`, `server/app.py:170-184`). O frontend as usa nas páginas `/replays` e `/reports`:

| Rota | Quem chama | Backend |
|---|---|---|
| `GET /replays` | `fe:src/components/pages/ReplayList.tsx:37` | `server/routes_replays.py:127` |
| `GET /replays/{id}` | `fe:src/api/replay.ts:111` | `:163` |
| `GET /replays/{id}/state?decision=\|round=&turn=` (devolve a visão **onisciente**, `reveal_all`) | `fe:src/api/replay.ts:115` | `:199` |
| `POST /replays/{id}/share` | `fe:src/components/ui/ShareCell.tsx:38` | `:188` |
| `GET /shares` | `fe:src/components/pages/ReplayList.tsx:42` | `server/routes_shares.py:31` |
| `DELETE /shares/{token}` | `fe:src/components/ui/ShareCell.tsx:69` | `:47` |
| `GET /bug-reports` | `fe:src/components/pages/BugReports.tsx:23` | `server/routes_bug_reports.py:54` |
| `PATCH /bug-reports/{id}` | `fe:src/components/pages/BugReports.tsx:44` | `:59` |
| `DELETE /bug-reports/{id}` | `fe:src/components/pages/BugReports.tsx:57` | `:73` |

### 2.2 Endpoints que o frontend não usa

| Rota | O que faz | Observação |
|---|---|---|
| `GET /heroes` | lista de nomes | `fetchHeroes` existe em `fe:src/api/rest.ts:23`, mas nenhum componente chama. O `CLAUDE.md` raiz usa a rota como teste de vida do proxy |
| `GET /games/{id}` | `{view, input_request, awaiting_input, winner, hero_names}` | `server/routes_games.py:250-268` |
| `POST /games/{id}/ready` | o mesmo que `SET_READY`, mas **avisa** os WebSockets | `:167-211` |
| `POST /games/{id}/cards`, `/uncommit`, `/pass`, `/planning-done`, `/input`, `/advance`, `/rollback`, `/cheats/gold` | as mesmas jogadas do WebSocket | `:271-612`. **Não avisam os WebSockets**: só repassam eventos de relógio vencido (`server/time_control.py:685-723`). Servem a testes e scripts |
| `POST /games` com `bots: {hero_id: {kind:"random"\|"heuristic"\|"ismcts", search?}}` | partida com bots no servidor | só na `ludoroo-ai` (`server/models.py:16-53`). O frontend `master` não manda `bots` |

## 3. WebSocket da partida

### 3.1 Conexão e identidade

- `GET /games/{game_id}/ws?token=<token>` (`server/ws.py:895-925`). O token vai na query, não em cabeçalho.
- Antes de aceitar, o servidor fecha com código próprio. O cliente trata 4001-4004 como finais e não tenta de novo (`fe:src/api/socket.ts:3-6`):

| Código | Razão |
|---|---|
| 4001 | `"Invalid token"` |
| 4003 | `"Token does not match game"` |
| 4004 | `"Game not found"` |

- **Um socket por token de jogador.** Um socket novo do mesmo token substitui o antigo. O antigo é fechado com 4002 `"Connection superseded by a newer session"` (`server/ws.py:245-249`, `:932-952`). O token de espectador aceita **qualquer número** de sockets (`:936-937`).
- Ao conectar, o servidor manda logo uma `STATE_UPDATE` **sem eventos**, montada para aquele destinatário (`:943-944`). Na primeira conexão de um jogador, marca a partida como "entrou alguém" e grava (`:954-956`).
- **Quem é quem.** O cliente descobre o próprio herói pela visão: é o único herói cujo `deck` vem como lista. Para os outros, vem `{count}` (`fe:src/hooks/useGameSocket.ts:604-613`). O servidor não manda o `hero_id` explicitamente.

### 3.2 Mensagens do cliente para o servidor

Todo texto é JSON. JSON inválido recebe `{"type":"ERROR","detail":"Invalid JSON"}` (`server/ws.py:967-974`). Espectador só pode mandar `GET_VIEW`. Qualquer outra coisa recebe `ERROR "Spectators can only GET_VIEW"` (`:978-983`).

| `type` | Campos | Quem manda no frontend | Tratamento |
|---|---|---|---|
| `COMMIT_CARD` | `card_id`, `client_action_id?` | `fe:src/hooks/useGameSocket.ts:417` | `server/ws.py:443-474` |
| `UNCOMMIT_CARD` | — | `:424` | `:477-507` |
| `PASS_TURN` | — | `:429` | `:592-612` |
| `FINISH_PLANNING` | — | `:436` | `:570-589` |
| `SUBMIT_INPUT` | `selection`, `request_id` (eco do pedido) | `:446-461` | `:405-440` |
| `ROLLBACK` | — | `:441` | `:615-638` |
| `STARTING_POSITION` | `op:"move", destination:{q,r,s}` · `op:"request_swap", target` · `op:"respond_swap", request_id, accept` · `op:"cancel"` | `:411` | `:510-546` |
| `SET_READY` | `ready: bool` | `:468` | `:549-567` |
| `CHEATS_GOLD` | `hero_id`, `amount` | `:560` | `:641-690` |
| `GET_VIEW` | — | `:463` | `:1135-1137` |
| `PING` | `target: {kind:"HEX", hex} \| {kind:"CARD", hero_id, zone, index?}` | `:473` | `:988-1006` |
| `POINTER` | `x, z` (números de -100 a 100) · `target_hero_id, zone` · `hidden:true` | `:483-533` | `:1013-1055` |
| `PROPOSE_OVERRIDE` | `family`, `op?`, `args?`, `to?` | `:537`, `:549` | `:838-876` |
| `VOTE_OVERRIDE` | `proposal_id`, `approve` | `:543` | `:882-887` |
| `CANCEL_OVERRIDE` | `proposal_id` | `:555` | `:889-892` |

Detalhes que o frontend aproveita:

- **`client_action_id`.** O frontend anexa às 9 mutações medidas (`fe:src/hooks/useGameSocket.ts:61-71`, `:400-402`). O servidor aceita só `[A-Za-z0-9._:-]{1,64}` (`server/ws.py:95`) e devolve o valor na resposta e na `STATE_UPDATE` do próprio autor (`:1172-1176`, `:312-313`). Serve só para medir latência.
- **Limites de ritmo no servidor.**
  - `PING` com menos de 0,45 s entre um e outro é descartado em silêncio (`server/ws.py:62`, `:989-992`). `PING` também é descartado nas fases RESOLUTION e LEVEL_UP (`:80`, `:996-997`).
  - `POINTER` com menos de 0,06 s é descartado (`:63`).
  - O cliente já limita a 500 ms e 60 ms (`fe:src/hooks/useGameSocket.ts:57-58`).
- **Zonas válidas.**
  - `POINTER`: `COMMIT PLAYED ULTIMATE DECK DISCARD SPELLBOOK STATUS WISH HAND SHEET`, e `target_hero_id` tem de começar com `hero_` (`server/ws.py:64-77`, `:1033-1041`).
  - `PING` de carta: `CURRENT EXTRA PLAYED DISCARD ULTIMATE CAST` (`:78`). O alvo tem de existir na mesa (`:101-173`).

### 3.3 Mensagens do servidor para o cliente

| `type` | Formato | Quando | O frontend |
|---|---|---|---|
| `STATE_UPDATE` | `{type, view, input_request?, awaiting_input:[hero_id], winner?, hero_names?, events?, client_action_id?}` (`server/ws.py:210-239`) | ao conectar; em `GET_VIEW`; depois de toda mutação, para todos; depois de prazo vencido, de jogada de bot e de override aplicado | troca `view`, `inputRequest`, `awaitingInput` e `winner`; manda `events` para a animação e para o log (só os últimos 100) (`fe:src/hooks/useGameSocket.ts:174-231`) |
| `ACTION_RESULT` | `{type, result_type:"INPUT_NEEDED"\|"ACTION_COMPLETE"\|"PHASE_CHANGED"\|"GAME_OVER", current_phase, events, input_request, awaiting_input, winner, client_action_id?}` (`server/ws.py:193-207`) | só para quem mandou a mutação | usa `input_request`, `awaiting_input` e `winner`. **Ignora os eventos**, que chegam de novo na `STATE_UPDATE` (`fe:src/hooks/useGameSocket.ts:233-244`) |
| `READY_UPDATED` | `{type, hero_id, ready}` | resposta ao `SET_READY` | ignora (`:246-249`) |
| `STARTING_POSITION_UPDATED` | `{type}` | resposta ao `STARTING_POSITION` | não tratado (cai fora do `switch`) |
| `PING` | `{type, ping_id: uuid hex, hero_id, target}` | para todos, inclusive quem mandou e os espectadores (`server/ws.py:176-190`) | mostra por 3,6 s, guarda até 8 (`fe:src/hooks/useGameSocket.ts:251-271`) |
| `POINTER` | `{type, hero_id, x?, z?, target_hero_id?, zone?, hidden?}` | para todos **menos** quem mandou (`server/ws.py:1044-1052`) | apaga ponteiro parado há mais de 4 s (`fe:src/hooks/useGameSocket.ts:141-154`) |
| `OVERRIDE_PROPOSED` | `{type, proposal_id (12 hex), proposer_hero_id, family, op, args, to, summary, eligible_voters, threshold, tally:{yes,no}, expires_at (segundos de época, float)}` (`server/overrides.py:153-167`) | para todos, inclusive espectadores | |
| `OVERRIDE_UPDATED` | `{type, proposal_id, tally}` | voto que não decide | |
| `OVERRIDE_RESOLVED` | `{type, proposal_id, outcome:"applied"\|"rejected"\|"expired"\|"cancelled", tally, reason?:{code, message}}` | decisão | mostra por 6 s |
| `PLAYER_LINK_REVEALED` | `{type, hero_id, token}` | `reveal_player` aprovado; **só para jogadores**, nunca espectadores (`server/ws.py:705-715`) | |
| `ERROR` | `{type, detail}` | erro de validação ou de regra | mostra por 5 s |

### 3.4 Ordem e garantias

- **Duas travas por partida** (`server/registry.py:49-50`):
  - `outbound_lock` serializa todo envio daquela partida;
  - `lock` serializa as mudanças de estado.

  A ordem é sempre `outbound_lock` e depois `lock`.
- **Ordem numa mutação** (`server/ws.py:1082-1237`):
  1. Debita o tempo do relógio e aplica os prazos já vencidos. Isso gera eventos `TIMER_EXPIRED` (`:1093-1097`).
  2. Executa o comando.
  3. Põe os eventos de relógio **na frente** dos eventos da resposta (`:1152-1157`).
  4. Grava a partida e agenda o próximo prazo (`finalize_timed_mutation`, `:1159-1160`).
  5. Manda ao autor a resposta (`ACTION_RESULT`, `READY_UPDATED`, `STARTING_POSITION_UPDATED` ou `ERROR`), com os eventos filtrados para ele.
  6. Manda a `STATE_UPDATE` do autor.
  7. Manda a `STATE_UPDATE` de cada outro jogador e dos espectadores. Todas são montadas do **mesmo** estado, sob a mesma trava (`:1205-1232`).
- **Erros de regra.** `NotYourTurnError`, `InvalidPhaseError`, `CardNotInHandError` e `ValueError` viram `ERROR` só para o autor. Se havia prazo vencido, os eventos de relógio vão para todos numa `STATE_UPDATE` (`:1253-1266`). Qualquer outra exceção derruba o laço do socket. Quem cai é a conexão do autor, não a partida. O cliente reconecta, porque o código de fechamento não é final.
- **Resposta inválida não é erro.**
  - Uma `selection` fora das opções faz o passo pedir de novo. Sai uma `ACTION_RESULT` com um pedido novo e **outro** `request_id` (`engine/handler.py:26-44`, `:83-95`).
  - Um `request_id` velho é erro: `ValueError` "does not match pending request", que vira `ERROR`.
- **Mutações que não vêm de um cliente** também mandam `STATE_UPDATE` a todos:
  - prazo vencido (`server/time_control.py:747-793`);
  - jogada de bot (`server/bots.py:252-257`);
  - override aplicado (`server/ws.py:803-808`);
  - `ready` por REST (`server/routes_games.py:200-210`).
- **Espectadores recebem uma mensagem só.** A mensagem de espectador é a mesma para todos e é serializada uma vez (`server/ws.py:315-319`, `:352-371`).
- **Sockets mortos.** São retirados no envio, sem derrubar o resto (`:374-384`).

### 3.5 Reconexão (cliente)

- O cliente desiste de um handshake depois de 10 s (`fe:src/api/socket.ts:9`).
- A espera entre tentativas começa em 1 s e dobra até 10 s (`:10-11`, `:162-168`).
- Ao voltar a aba ou a rede, tenta de novo na hora (`:120-127`).
- Os códigos 4001-4004 param as tentativas. Há um botão para tentar de novo (`fe:src/hooks/useGameSocket.ts:569-572`).
- Na reconexão, o estado inteiro chega na `STATE_UPDATE` inicial. Nada é reenviado. O log de eventos do cliente fica com o que ele já tinha visto.

### 3.6 Draft (WebSocket só de leitura)

- `GET /drafts/{id}/ws?token=` (`server/draft_ws.py:81-144`). Os códigos de fechamento são os mesmos (4001, 4003, 4004). Não há substituição de socket por token.
- O servidor manda `{"type":"STATE_UPDATE", draft, you, game_id, game_token}` ao conectar e depois de cada mudança feita por REST (`:53-78`).
- Do cliente, só `GET_VIEW` é aceito. O resto recebe `ERROR`.
- Quem usa no frontend: `fe:src/hooks/useDraftSocket.ts:30-60`.

## 4. Visão por jogador

**Quem monta:** `build_view(state, for_hero_id)` (`domain/views.py:25-131`). O tabuleiro sai de `_build_board_view` (`:508-569`), montado **uma vez por envio** e reaproveitado para todos (`server/ws.py:300-304`). Quem chama:

- `_build_state_update` (`server/ws.py:210-239`);
- REST (`server/routes_games.py:186`, `:259`);
- replay e compartilhamento, com `reveal_all=True` (`server/replay.py:677-696`);
- o bot (`automata/observation/projector.py:100`).

**Estrutura** (ordem das chaves como no Python):

```
phase, round, turn, current_actor_id, unresolved_hero_ids, unresolved_cards,
active_zone_id, battle_zones, wave_counters, cheats_enabled, tie_breaker_team,
teams{RED,BLUE}, board, effects, markers, tokens, board_entities, hero_pieces,
card_guess, card_reveal, starting_position, time_control, clock
```

- **`teams[cor]`** (`:210-220`): `color, life_counters, starting_life_counters, heroes[], minions[]`.
  - Herói (`:257-328`): `id, name, title, team, level, gold, items, wish_cast_count, rune_slots, hand, hand_size, deck, spellbook, cast_spells, played_cards, current_turn_card, extra_turn_card, can_commit_second_card, discard_pile, ultimate_card`.
  - Lacaio (`:331-339`): `id, type, team, value, is_heavy`.
- **Carta, visão completa** (`:356-395`): `id, name, image_id, tier, color, primary_action, primary_action_value, secondary_actions, effect_id, effect_text, initiative, state, is_facedown, is_ranged, range_value, radius_value, item, is_active` e, nas magias, `spell_rank`.
- **Carta virada vista por outro** (`:396-415`): sem `id`, `name`, `image_id`, `is_ranged`, `range_value`, `radius_value`; `item: null`. Os valores vêm da face visível (`current_*`).
- **`board`**: `map`, `tiles{"q_r_s": {hex, zone_id, is_terrain, occupant_id, spawn_point}}`, `zones{id: {id, neighbors, spawn_points}}`, `entity_locations{id: hex}`.
- **`unresolved_cards`**: só na RESOLUTION. `[{hero_id, initiative, card}]` na ordem real de ação. A ordem leva em conta a moeda, empates entre times e o Reverse Time do Emmitt (`:134-207`).
- **`tokens`**: ordenados por id. `{id, name, token_type, owner_id, is_facedown, is_passable, hex}` (`:609-644`).
- **`clock`**: `public_clock_view` extrapolado para o instante do envio (`domain/time_control.py:413-451`). O frontend anota `client_received_at_ms` ao receber (`fe:src/hooks/useGameSocket.ts:202-207`).
- **`starting_position`**: `{destinations, swap_targets, requests:[{id, from, to}]}`. Só para o próprio herói, e só em R1T1 PLANNING sem carta comprometida (`engine/starting_positions.py:175-193`).

**O que fica escondido de quem não é o dono** (`domain/views.py:223-415`; regra: visibilidade depende da face da carta, não do time):

| Item | Dono vê | Outros jogadores e espectador veem |
|---|---|---|
| `hand` | as cartas | `[]` e `hand_size` |
| `deck` | lista de cartas | `{count}` |
| `spellbook` | as magias | `{count}` (`null` para quem não tem magia) |
| `current_turn_card`, `extra_turn_card`, `ultimate_card` | completa | completa se virada para cima; senão, a face mascarada |
| `played_cards`, `discard_pile` | carta virada para baixo também mascarada | idem |
| `items` | os atuais | durante o LEVEL_UP, a foto de antes da fase (`state.upgrade_reveal_snapshot`), para não revelar o upgrade escolhido (`:236-238`, `:267`) |
| `can_commit_second_card` | verdadeiro na janela de duas cartas (Emmitt) | sempre `false` |
| `extra_turn_card` em PLANNING | a primeira carta comprometida de quem joga duas (`:249-255`) | mascarada, se virada |
| fichas viradas (minas) | o tipo real | `token_type:"mine"`, `name:"Mine"` (`:627-632`) |
| `starting_position` | o seu | `null` |
| `card_guess`, `card_reveal` | públicos; a carta aparece só depois de revelada | idem |

O espectador recebe `build_view(state, None)`: ninguém é dono (`server/ws.py:316`).

**Pedido de decisão por destinatário** (`server/visibility.py:21-78`):

- O `input_request` vai só a quem pode responder: o próprio herói, todos do time se o pedido for `"team:COR"`, ou todos se for `"simultaneous"`.
- No pedido simultâneo de upgrade, cada um recebe só a sua entrada de `players`. Quem não tem upgrade pendente não recebe pedido.
- O espectador nunca recebe.
- `awaiting_input` (quem está sendo esperado) é público e vai a todos.

**Medidas** (partida aleatória, visão a cada 10 decisões):

| | 3×3 (2.894 decisões) | 5×5 (3.018 decisões) |
|---|---|---|
| visão de jogador | mediana 99 KB, máx. 105 KB | mediana 110 KB, máx. 129 KB |
| visão de espectador | 89 KB / 96 KB | 99 KB / 120 KB |
| tabuleiro dentro da visão | 73 KB (quase fixo) | 73 KB |

## 5. Eventos

### 5.1 Formato

`GameEvent` (`domain/events.py:80-88`), serializado com `model_dump()` em todo lugar. As chaves aparecem sempre, nesta ordem, e valem `null` quando vazias:

```json
{"event_type": "UNIT_MOVED", "actor_id": "hero_arien", "target_id": null,
 "from_hex": {"q": 0, "r": 1, "s": -1}, "to_hex": {"q": 1, "r": 0, "s": -1},
 "metadata": {"range": 3}}
```

- `event_type` é texto: o valor do `GameEventType`, 38 valores (`domain/events.py:19-70`).
- `from_hex` e `to_hex` são `{q,r,s}`, não objetos `Hex`.
- Em `metadata` vão ids em texto, valores de enum em texto, inteiros, booleanos, listas e um dicionário (`rune_slots`).
- O tipo no frontend (`fe:src/types/game.ts:557-605`) espelha os mesmos 38 tipos e aceita tipo desconhecido.

### 5.2 Regras de emissão (o que o motor Rust tem de reproduzir)

- **Quase todo evento nasce num passo.** O passo devolve a lista em `StepResult.events`. O laço junta tudo até a próxima decisão (`engine/handler.py:47-101`). Por construção (`GameEvent(` no código):

| Onde | Construções |
|---|---|
| passos do motor e `effect_manager` | 66 |
| `takahide_effects` | 2 |
| servidor (2 de ouro de trapaça, 1 de relógio) | 3 |

- **Eventos de passos abortados também saem** (`engine/handler.py:76-77`).
- **Um passo pode emitir e pedir decisão no mesmo resultado.** Os eventos saem com o pedido: `GuessCardColorStep` emite `CARD_SELECTED_FOR_GUESS` uma única vez, controlado por `selection_announced` (`engine/steps/selection.py:1015-1030`).
- **Os eventos de um comando são todos os do processamento até parar.** Parar é: próxima decisão, pilha vazia ou fim de jogo. Esses eventos vão no `SessionResult.events` (`engine/session.py:30-37`, `:387-419`).
- **Comandos de planejamento não têm eventos**, exceto o último, que dispara a revelação e a resolução (`engine/session.py:364-385`).
- **Eventos de relógio vêm na frente** (`server/ws.py:1152-1157`, `server/time_control.py:839-844`).
- **O ensaio de opções usa "saiu algum evento?" como sinal de efeito** (`engine/probe.py`). Então o conjunto de eventos até a primeira decisão também é regra de menu (`docs/pesquisa/inventario-do-motor.md`, área 9).

### 5.3 Filtro por destinatário

`events_for_viewer(events, state_depois, hero_id)` (`server/visibility.py:216-269`) é aplicado:

- na `STATE_UPDATE` de cada destinatário (`server/ws.py:310-311`, `:317-318`);
- na `ACTION_RESULT` do autor (`:1165-1171`);
- nas respostas REST (`server/routes_games.py:81`).

O que o filtro faz:

1. `GUESSED_CARD_REVEALED` e `CARD_REVEALED` passam inteiros. São revelações públicas de propósito (`:229-243`).
2. Nos outros, `metadata` é percorrido em profundidade (`:165-207`). Toda string que for id de uma carta **que o destinatário não vê no estado depois da mudança** vira `null`.
   - Em chaves que contêm `card` ou `spell`, também vira `null` uma string igual ao **nome** de uma carta escondida.
   - Em chaves que contêm `card` ou `spell`, as listas perdem os `null`.
3. `TOKEN_PLACED` de ficha virada que não é do destinatário sai com `token_type:"mine"` (`:258-265`). O `MINE_TRIGGERED` revela de propósito.

A visibilidade de carta segue `_card_visible_to` (`:118-132`):

- mão, baralho e livro de magias: só o dono;
- jogadas e descarte: se virada para cima;
- carta do turno e ultimate: o dono, ou se virada para cima.

### 5.4 Catálogo

Legenda das colunas:

- **Campos:** quais de `actor_id` (A), `target_id` (T), `from_hex` (F) e `to_hex` (P) o passo preenche.
- **Frontend:** **anim** = animação 3D; **log** = texto do log (`fe:src/utils/eventLogText.ts:111-317`); **outro** = outra tela.

Os caminhos do Python são relativos a `src/goa2/`; `steps/` é `engine/steps/`.

| Tipo | Emitido em (passo) | Campos | `metadata` | Frontend |
|---|---|---|---|---|
| UNIT_MOVED | `steps/movement.py:277` `MoveUnitStep` (A = unidade movida) | A F P | `range` | log (distância de F a P) |
| | `steps/movement.py:1618` `DirectionalMoveUnitsStep` | A F P | `direction`, `simultaneous` | log |
| TOKEN_MOVED | `steps/markers.py:936` `MoveTokenStep` | A T F P | `range` | log |
| | `steps/markers.py:170` `PlaceTokenStep` (ficha trocada de lugar) | A T F P | `token_type`, `replaced: true` | log (`replaced` muda o texto) |
| | `steps/movement.py:1005` `PlaceUnitStep` (quando o colocado é ficha; A = quem age, T = ficha) | A T F P | — | log |
| UNIT_PLACED | `steps/movement.py:1013` `PlaceUnitStep` (A = unidade) | A F P | — | log |
| | `steps/movement.py:538` `FastTravelUnitStep` | A F P | — | log |
| | `steps/combat.py:1299` `RespawnMinionAtHexStep._place_minion` | A F P | — | log |
| | `steps/combat.py:1450` `RespawnMinionAtHexStep._resolve_legacy` | A F P | — | log |
| | `steps/pieces.py:187` `SpawnHeroPieceStep` | A T P | `owner_hero_id` | log |
| TOKEN_PLACED | `steps/markers.py:237` `PlaceTokenStep` | A T P | `token_type` (vira `"mine"` no filtro) | log |
| BOARD_ENTITY_PLACED | `steps/markers.py:831` `PlaceTurretStep` | A T F P | `entity_kind`, `is_obstacle` | log (F presente = "moved") |
| UNIT_PUSHED / TOKEN_PUSHED | `steps/movement.py:1386` `PushUnitStep` (A = quem empurra, T = empurrado) | A T F P | `distance`, `collision` | log |
| UNITS_SWAPPED | `steps/movement.py:1104` `SwapUnitsStep` | A T F P | — | log |
| COMBAT_RESOLVED | `steps/combat.py:320` `ResolveCombatStep` (5 saídas, `:345-406`) | A T | `attack_value`, `defense_value` (int ou `null`), `modifier_value`, `outcome: "DEFEATED"\|"BLOCKED"` | **anim** (avanço do atacante, `fe:src/components/board3d/anim/AnimatedUnit.tsx:116-128`; número ou BLOCKED flutuando, `fe:src/components/board3d/anim/CombatEffects.tsx:145-155`), log |
| UNIT_DEFEATED | `steps/combat.py:573` `DefeatUnitStep` | A T | — | log |
| | `steps/combat.py:950` `CheckMinionProtectionStep._defeat_events` | A T | — | log |
| UNIT_REMOVED | `steps/combat.py:480` `RemoveUnitStep` | T F | — | log |
| | `steps/pieces.py:501` `RemoveHeroPieceStep` | A T F | `owner_hero_id`, `voluntary` | log |
| TOKEN_REMOVED | `steps/markers.py:104` `RemoveTokenStep` | A T F | `effects_removed` | log |
| | `steps/combat.py:847` `CheckMinionProtectionStep` | A T F | `effects_removed` | log |
| | `steps/combat.py:1089` `RespawnHeroStep` | A T F | `reason: "respawn"` | log |
| | `steps/phases.py:229` `EndPhaseCleanupStep._clear_tokens` | A T F | `effects_removed` | log |
| BOARD_ENTITY_REMOVED | `steps/markers.py:866` `RemoveTurretStep` | A T F | `entity_kind: "turret"` | log |
| EFFECT_CREATED | `steps/effects.py:257` `CreateEffectStep` (A = quem age ou `"system"`) | A | `effect_type`, `duration`, mais `split_axis`/`split_value` (fenda do NebKher) e `named_color` | log |
| | `steps/cards.py:129` `SetCardInitiativeStep` | A T | `effect: "initiative_override"`, `card_id`, `value` | log |
| | `steps/effects.py:369` `ScheduleJourneyReturnStep` | A T | `effect_type: "immunity_enemy_actions"` | log |
| | `steps/effects.py:426` `ScheduleActionControlStep` | A T | `effect: "action_control"`, `controller_id`, `card_id` | log |
| MARKER_PLACED | `steps/markers.py:1019` `PlaceMarkerStep` | A T | `marker_type`, `value` | log |
| MARKER_REMOVED | `steps/markers.py:1054` `RemoveMarkerStep` | — | `marker_type` | log |
| GOLD_GAINED | `steps/combat.py:648` `DefeatUnitStep` | A | `amount`, `reason: "kill"` | **anim** (+N sobre A, `fe:src/components/board3d/anim/CombatEffects.tsx:156-160`), log (`reason` vira texto, `fe:src/utils/eventLogText.ts:102-109`) |
| | `steps/combat.py:668` `DefeatUnitStep` | A | `reason: "assist"` | anim, log |
| | `steps/combat.py:730` e `:961` | A | `reason: "minion_kill"` | anim, log |
| | `engine/effect_manager.py:70` `award_minion_defeat_bounties` | A T | `amount: 1`, `reason: "minion_defeat_bounty"` | anim, log |
| | `steps/cards.py:1521` `GainCoinsStep` | A | `reason: "effect"` | anim, log |
| | `steps/cards.py:1757` `StealCoinsStep` | A T | `reason: "steal"` | anim, log |
| | `server/ws.py:674`, `server/routes_games.py:595` (trapaça) | A | `reason: "cheat"` | anim, log |
| GOLD_LOST | `steps/cards.py:1559` `LoseCoinsStep` | A T | `amount`, `owner_id`, `reason: "effect"` | log |
| ITEM_GAINED | `steps/cards.py:1703` `GainItemStep` | A | `stat_type`, `amount` | log |
| | `steps/cards.py:1192` `SwapItemCardStep` | A | `stat_type`, `amount`, `source_card_id` | log |
| | `steps/cards.py:2461` `ConvertCardToItemStep` | A | `stat_type`, `amount`, `source_card_id` | log |
| LIFE_COUNTER_CHANGED | `steps/combat.py:690` `DefeatUnitStep` | — | `team` (nome), `change` (negativo), `remaining` | **outro** (pisca a barra do time, `fe:src/components/ui/PhaseBar.tsx:63-70`), log |
| | `steps/combat.py:2187` `SpendAdditionalLifeCounterStep` | T | o mesmo + `reason: "additional_life_counter"` | outro, log |
| | `steps/combat.py:2256` `RestoreSpentLifeCounterStep` | A | o mesmo + `reason: "life_counter_restored"` | outro, log |
| CARD_RETRIEVED | `steps/cards.py:1326` e `:1369` `RetrieveCardStep` | A | `card_id`, `card_name` | log |
| | `steps/cards.py:1415` `RetrieveUnresolvedCardStep` | A | `card_id`, `card_name`, `kept_card_id`, `source: "alternative_timelines"` | log |
| | `scripts/takahide_effects.py:713` | A | `card_id`, `source: "ready_for_war"` | log |
| CARD_SELECTED_FOR_GUESS | `steps/selection.py:1018` `GuessCardColorStep` (sai **junto** com o pedido) | A T | `attempt` | log |
| GUESSED_CARD_REVEALED | `steps/selection.py:1222` `RevealAndResolveGuessStep` | A T | `attempt`, `card_id`, `card_name`, `card_color`, `guessed_color`, `guess_correct` | log |
| CARD_REVEALED | `steps/cards.py:1626` `RevealHandCardStep` | A T | `owner_id`, `card_id`, `card_name`, `card_color`, `card_tier`, `tier_value` | log |
| SPELL_CAST | `steps/spells.py:127` `CastSpellStep` | A | `spell_id`, `owner_id`, `caster_id` | **outro** (carta grande por 6 s, `fe:src/hooks/useSpellCastReveal.ts:28-44`), log |
| SPELL_REMOVED_FROM_SPELLBOOK | `steps/spells.py:310` `RemovePreparedSpellsStep` | A | `spell_id`, `owner_id`, `caster_id` | log |
| SPELLBOOK_PREPARED | `steps/spells.py:233` `PrepareSpellbookStep` | A | `returned_spell_ids`, `spellbook_count` | log |
| WISH_CAST_COUNT_CHANGED | `steps/spells.py:187` `WishSequenceStep` | A | `count`, `required` | log |
| RESOLVED_CARDS_SWAPPED | `steps/cards.py:1274` `SwapResolvedCardsStep` | A T | `card_a_id`, `card_b_id` | log |
| DECK_CARD_SWAPPED | `steps/cards.py:1073` `SwapWithDeckCardStep` | A | `outgoing_card_id`, `incoming_card_id`, `incoming_card_state`, `incoming_is_facedown` | log |
| | `scripts/takahide_effects.py:700` | A | `outgoing_card_id`, `incoming_card_id`, `source: "ready_for_war"` | log |
| MINION_PROTECTED | `steps/combat.py:927` | A T | `discarded_card_id`, `effect_id` | log |
| | `steps/combat.py:854` | A T | `sacrificed_token_id`, `effect_id` | log |
| TURN_ENDED | `steps/phases.py:147` `FinalizeHeroTurnStep` | A | — | log (separador de turno) |
| GAME_OVER | `steps/combat.py:2309` `TriggerGameOverStep` | — | `winner`, `winner_type: "TEAM"\|"HERO"`, `condition` (`ANNIHILATION`, `LANE_PUSH`, `LAST_PUSH`, `WISH`, `A_FISTFUL_OF_COINS`, `override_life_counters`) | outro, log |
| | `steps/combat.py:2204` `SpendAdditionalLifeCounterStep` | — | **outro formato:** `reason: "annihilation"`, `winning_team` (sem `winner`; o log mostra só "Game over") | log |
| TIMER_EXPIRED | `server/time_control.py:308` `_timer_event` (A = herói) | A | `clock_kind`, `automatic_action`, mais `request_id`, `selection`, `card_id`, `team`, `eligible_hero_ids` | log (`fe:src/utils/eventLogText.ts:330-351`) |
| MINE_TRIGGERED | `steps/movement.py:783` `TriggerMineStep` (T = mina) | A T F | `token_type`, `is_blast` | **anim** (anel em T, `fe:src/components/board3d/anim/CombatEffects.tsx:161-165`), log |
| HERO_LAUGHED | `steps/effects.py:818` `LaughStep` | A | — | log |
| TIE_BREAKER_FLIPPED | `steps/utility.py:61` `FlipTieBreakerCoinStep` | — | `tie_breaker_team`, `coin_face` | log |
| RUNES_PLACED | `steps/markers.py:1111` `PlaceRunesStep` | A | `rune_slots: {"1": "axe", ...}` | log |

O log do frontend guarda nomes. Para isso, ele resolve `actor_id`, `target_id` e as chaves `owner_id`, `caster_id`, `controller_id` e `owner_hero_id` contra a visão nova e a anterior (`fe:src/utils/eventLogText.ts:25-67`). Um id que some do estado na mesma mudança (lacaio derrotado) ainda é achado na visão anterior.

**Frequência medida** (partidas aleatórias; jogo humano tem mais combate):

- Mediana de 0 eventos por mutação; máximo de 5 (3×3) e de 10 (5×5).
- Em bytes, a mediana é a lista vazia (`[]`); o máximo foi 1,4 KB por mutação.
- Os tipos mais comuns: `TURN_ENDED`, `UNIT_MOVED`, `TIE_BREAKER_FLIPPED`, `UNIT_PLACED`, `EFFECT_CREATED`.

## 6. Pedidos de decisão

### 6.1 Modelo e formato

- **`InputRequest`** (`domain/input.py:154-180`): `id` (uuid hex), `request_type`, `player_id`, `prompt`, `options: [InputOption{id, text, metadata}]`, `can_skip`, `can_rollback`, `context`.
- **`player_id`** pode ser um herói, `"team:RED"`/`"team:BLUE"` ou `"simultaneous"`.
- **No fio** vai `to_dict()` (`:210-318`). As chaves fixas são `request_id, type, prompt, player_id`.
  - `can_skip: true` e `can_rollback: true` só aparecem quando verdadeiros.
  - As chaves de `context` entram no topo sem sobrescrever (`:313-316`).
- **Formato das opções por tipo:**

| Tipo | Opções no fio |
|---|---|
| `SELECT_UNIT`, `SELECT_UNIT_OR_TOKEN`, `SELECT_NUMBER`, `SELECT_CARD` | `valid_options: [valor]` e `candidates` (cópia). Em `SELECT_NUMBER` e `SELECT_CARD`, também `options: [{id, text}]` se algum rótulo diferir do id |
| `SELECT_HEX` | `valid_options` e `valid_hexes`: `[{q,r,s}]` |
| `CHOOSE_RESPAWN` | `valid_hexes` (casas) ou `options: [id]`; `valid_hexes` do contexto prevalece |
| `CHOOSE_RESPAWN_HEX` | `valid_hexes` |
| `CONFIRM_PASSIVE` | `options: ["YES", "NO"]` (só ids) |
| `CHOOSE_ACTION`, `SELECT_OPTION`, `SELECT_CARD_OR_PASS` e os demais | `options: [{id, text, **metadata}]` |
| `CHOOSE_ACTOR` | `player_ids: [hero_id]` e `team` |
| `UPGRADE_PHASE` | `players: {hero_id: {remaining, options: [{color, tier, pair: [id, id], card_details: [Card.model_dump(), Card.model_dump()]}]}}` (`engine/steps/cards.py:2502-2515`, `:2577-2578`) |

- **Valor de uma opção** (`selection_value`, `domain/input.py:140-151`):
  - casa: `{q,r,s}`;
  - `metadata.raw`, se houver;
  - id numérico: inteiro;
  - senão, o id em texto.
- **Opção de casa** criada a partir de `Hex`: `id = "hex_q_r_s"`, `text = "(q,r,s)"` (`:116-134`).
- **`request_id` estável.** Enquanto o passo espera, o `request_id` não muda (`pending_request_id`, `engine/handler.py:85-89`). Esse campo fica no passo e é gravado com a partida. Resposta inválida ou novo pedido geram outro id.
- **Contradição no código.** O comentário em `server/time_control.py:807-809` diz que os ids "são refeitos ao restaurar o save". O handler reaproveita o id gravado. Na prática o id sobrevive ao restart; **não testei**.
- **Controle do Hanu.** Quando há controle, `player_id` vira o controlador e `context.controlled_hero_id` guarda o controlado (`engine/handler.py:90-94`).
- **`can_rollback`.** É ligado pela sessão, não pelo passo (`engine/session.py:304`, `:178`).

### 6.2 Catálogo (quem pede o quê)

Caminhos relativos a `src/goa2/engine/steps/`.

| Passo | Tipo | `player_id` | `can_skip` | Contexto extra |
|---|---|---|---|---|
| `SelectStep` (`selection.py:459`), o mais usado (540 construções nos efeitos) | `SELECT_UNIT` \| `SELECT_HEX` \| `SELECT_CARD` \| `SELECT_NUMBER` \| `SELECT_UNIT_OR_TOKEN` \| `SELECT_OPTION`, conforme o alvo | quem age (ou `prompt_player_id`) | `not is_mandatory` | — |
| `MultiSelectStep` (`selection.py:632`) | `SELECT_UNIT` | quem age | quando já pode terminar; termina com `"DONE"` | — |
| `ChooseMinionRemovalStep` (`selection.py:737`) | `SELECT_UNIT` | `team:<perdedor>` | não | — |
| `AskConfirmationStep` (`selection.py:772`) | `SELECT_OPTION` | | não | — |
| `ResolveTieBreakerStep` (`selection.py:870`) | `CHOOSE_ACTOR` | `team:<cor>` | não | `team` |
| `GuessCardColorStep` (`selection.py:1030`), `ChooseCardColorStep` (`:1076`), `ChooseRuneStep` (`:1140`) | `SELECT_OPTION` | | não | — |
| `ResolveCardStep` (`cards.py:922`) | `CHOOSE_ACTION`; opções `{id: "ATTACK"..., text: "Primary: ATTACK (4)", type, value}` (`:768-830`) | o herói | não | — |
| `PerformPrimaryActionStep` (`cards.py:1895`), `PerformCardActionStep` (`cards.py:2133`) | `CHOOSE_ACTION` | | não | — |
| `RetrieveUnresolvedCardStep` (`cards.py:1432`) | `SELECT_CARD` | | não | — |
| `ResolveUpgradesStep` (`cards.py:2510`) | `UPGRADE_PHASE`; resposta `{hero_id, card_id}` | `simultaneous` | não | `players` |
| `ConfirmResolutionStep` (`reactions.py:434`) | `CHOOSE_ACTION`, `"Confirm your action."`, opção `CONFIRM` | o dono do turno | não | — |
| `ReactionWindowStep` (`reactions.py:241`) | `SELECT_CARD_OR_PASS`; opções com `defense_value`, `base_defense` | o defensor | não | `attack_value`, `minion_modifier`, `defense_needed` |
| `RespawnHeroStep` (`combat.py:1113`, `:1057`) | `CHOOSE_RESPAWN` / `CHOOSE_RESPAWN_HEX` | | não | `valid_hexes` |
| `RespawnMinionStep` (`combat.py:1185`), `RespawnMinionAtHexStep` (`:1395`, `:1481`), `ReturnMinionToZoneStep` (`:2143`, `team:<cor>`) | `SELECT_HEX` | | não | — |
| `RespawnMinionAtHexStep._minion_request` (`combat.py:1312`) | `SELECT_OPTION` | | não | — |
| `CheckMinionProtectionStep` (`combat.py:887`) | `SELECT_CARD` | | **sim** | — |
| `OfferPassiveStep` (`effects.py:775`) | `CONFIRM_PASSIVE` | | não | `card_id`, `card_name` |
| `PlaceRunesStep` (`markers.py:1130`) | `SELECT_OPTION` | | não | — |
| `MinePathChoiceStep` (`movement.py:729`) | `SELECT_OPTION` | | não | — |
| `ResolveDisplacementStep` (`movement.py:1709`, `:1722`, `:1782`) | `SELECT_HEX` / `SELECT_UNIT` | `team:<cor>` | não | `context_unit_id` (no `:1782`) |
| `ChooseActingPieceStep` (`pieces.py:83`), `RazzleMirroredPushStep` (`:309`, `:328` `SELECT_NUMBER`), `RemoveHeroPieceStep` (`:548`, pulável), `SpawnHeroPieceStep` (`:214` `SELECT_HEX`, pulável) | | | | — |
| `CastSpellStep` (`spells.py:62`), `RemovePreparedSpellsStep` (`:274`, pulável) | `SELECT_CARD`; opções com `metadata.revealed_to_chooser` | | | — |
| `MayRepeatNTimesStep` (`utility.py:424`) | `SELECT_OPTION` | | não | — |

Os tipos `NONE`, `ACTION_CHOICE`, `MOVEMENT_HEX`, `DEFENSE_CARD`, `TIE_BREAKER`, `SELECT_ALLY`, `FAST_TRAVEL_DESTINATION`, `SELECT_ENEMY` e `UPGRADE_CHOICE` existem no enum (`domain/input.py:52-60`), mas **nenhum passo os emite**. O `ACTION_CHOICE` só aparece como comparação em `server/time_control.py:269`.

### 6.3 Respostas

- WebSocket `{"type":"SUBMIT_INPUT", "request_id", "selection"}`.
- A `selection` é um destes:
  - id em texto;
  - inteiro;
  - `{q,r,s}`;
  - `{hero_id, card_id}` (upgrade);
  - `null`;
  - os textos reservados `"SKIP"` (pular opcional) e `"DONE"` (terminar seleção múltipla) (`domain/input.py:26-27`).

  **`null` não pula**: o passo pede de novo.
- O servidor confere, antes do motor (`server/errors.py`, `server/ws.py:410-418`):
  - se é a vez de quem responde (`validate_input_turn`);
  - se a resposta de `CHOOSE_ACTOR` vem de um herói empatado (só na `ludoroo-ai`);
  - no upgrade simultâneo, se o jogador responde pelo próprio herói.

### 6.4 Como o frontend mostra

- O tipo decide onde a escolha acontece (`fe:src/components/pages/GameView.tsx:71-86`, `:465-514`):

| Onde | Tipos |
|---|---|
| no tabuleiro | `SELECT_HEX`, `SELECT_UNIT`, `SELECT_UNIT_OR_TOKEN`, `CHOOSE_RESPAWN_HEX` |
| no painel de escolha | `CHOOSE_ACTION`, `SELECT_OPTION`, `SELECT_NUMBER`, `CONFIRM_PASSIVE`, `CHOOSE_ACTOR`, `CHOOSE_RESPAWN` |
| nas cartas | `SELECT_CARD`, `SELECT_CARD_OR_PASS` (defesa, com `defense_needed`, `attack_value` e `minion_modifier`, `:669-713`) |
| tela própria | `UPGRADE_PHASE` |

- **É minha vez?** Sim se `player_id` é o seu herói ou `team:<seu time>` (`:465-469`). O botão de desfazer e o atalho `u` aparecem com `can_rollback` (`:820-821`, `:1197-1249`).
- **Dependência de texto.** O frontend reconhece pedidos pelo texto (`fe:src/utils/direction.ts:26-31`, `fe:src/utils/realitySplit.ts:13-28`):
  - `SELECT_NUMBER` com "direction" no prompt e 6 opções `"0".."5"` vira setas;
  - `SELECT_NUMBER` com "line of spaces" no prompt e 3 opções cujo texto tem `q-axis`, `r-axis` ou `s-axis` vira linhas no tabuleiro.
- **Unidades fora do tabuleiro.** Um `SELECT_UNIT` cujas unidades estão todas fora do tabuleiro vira lista (`fe:src/utils/offBoardUnitChoice.ts:11-50`).

## 7. Voltar a partida: desfazer e rewind

O frontend tem duas funções diferentes. Nenhuma guarda uma lista de estados.

### 7.1 Desfazer (`ROLLBACK`)

- **Mensagem.** WebSocket `{"type":"ROLLBACK"}` (`fe:src/hooks/useGameSocket.ts:441-444`). Existe também `POST /games/{id}/rollback`, que o frontend não usa.
- **Quem pode.** Só quem responde ao pedido atual (`ManagedGame.current_responder`, `server/registry.py:75-90`), e só se o pedido veio com `can_rollback` (`server/ws.py:615-638`).
- **Até onde.** Até a "âncora": o **primeiro pedido acionável do dono do turno** no trecho atual (`engine/session.py:212-304`). A âncora cai:
  - quando chega um pedido para outro jogador (defesa, por exemplo), que é uma fronteira de trecho;
  - quando algo escondido é revelado: mina disparada (`engine/steps/movement.py:804`), revelação de palpite (`engine/steps/selection.py:1204`), carta revelada (`engine/steps/cards.py:1611`);
  - quando muda o dono do turno.

  Escolha automática por fim de tempo (`server/time_control.py:427`) ou por bot (`server/bots.py:393`) **congela** o desfazer até o fim da resolução.
- **O que restaura.** O estado da foto. O relógio fica como está: voltar não devolve tempo (`engine/session.py:165-170`). A foto continua, para poder voltar de novo. Gera o registro `{"type":"rollback"}` no log de replay.
- **O que guarda.** **Uma** foto por partida (`GameSession._rollback_snapshot`). É o estado em JSON sem tabuleiro, relógio e configuração de tempo (`engine/session.py:183-196`).
  - Vai inteira no save (`engine/persistence.py:59-60`).
  - Some quando o turno acaba (`:245-248`).
  - Medida: mediana de 114 KB (3×3) e 191 KB (5×5) em JSON. Na memória do Python é um dicionário, bem maior que isso.
- **O pedido de confirmar.** No fim de cada ação de herói o motor empilha `ConfirmResolutionStep` (`engine/phases.py:440`, `engine/steps/selection.py:897`). Ele pede `"Confirm your action."` com a opção `CONFIRM` (`engine/steps/reactions.py:405-440`). É ali que se desfaz a ação inteira.
  - Ele pula sozinho se o desfazer está congelado ou se uma fronteira derrubou a âncora.
  - **Com as fotos desligadas, o Python mantém o pedido.** O bot usa `create_rollback_snapshots=False`, e a sessão continua tratando âncoras e fronteiras, só não tira a foto (`engine/session.py:295-302`).

  Ou seja, desligar o desfazer no Rust **não pode** tirar o "Confirm": o bot o responde e a conferência de regras compara esse pedido.

### 7.2 Rewind (voltar por votação)

- **No frontend.** Aba "Rewind" do painel de overrides (`fe:src/components/ui/OverridePanel.tsx:884-915`). Ela lista `GET /games/{id}/overrides/history`. Clicar numa decisão manda `PROPOSE_OVERRIDE {family:"rewind", to:<índice>}`. Isso significa "voltar ao momento **antes** dessa decisão". As linhas já desfeitas por um rewind anterior ficam cinza (`superseded`), e o registro `ov_rewind` não pode ser escolhido.
- **Votação** (`server/overrides.py:79-147`):
  - Uma proposta por vez.
  - Votam os jogadores **conectados** no momento da proposta. O proponente conta como sim.
  - Passa com mais da metade.
  - Vence em 120 s (`GOA2_OVERRIDE_TIMEOUT_SECONDS`) e expira como rejeitada (`server/ws.py:819-835`).
  - O relógio pausa enquanto a proposta está aberta (`:867`).
- **Quem e até onde.**
  - Qualquer jogador conectado propõe.
  - O alvo é qualquer índice de `0` a `len(decisões)` do log (`server/ws.py:861-865`).
  - `0` volta ao início da partida.
- **Como aplica** (`server/ws.py:757-771`, `server/replay.py:640-652`):
  1. Lê o log de replay **do disco**.
  2. Refaz a partida do zero: a semente do cabeçalho e as decisões "efetivas" até `to`. Um `ov_rewind` anterior conta como movimento de cursor (`effective_indices`, `:452-468`).
  3. Isso roda num **processo separado** (`run_heavy`, pool de 3 processos, `server/workers.py:42-102`).
  4. Troca a `GameSession` inteira.
  5. Acrescenta `{"type":"ov_rewind", "to", "voters"}` ao log. O log **nunca é cortado**.
  6. Manda `OVERRIDE_RESOLVED` e uma `STATE_UPDATE` sem eventos.
- **O que guarda.** Nada além do log de replay. Não há fotos para o rewind. O log fica em três lugares:
  - no arquivo `data/replays/<id>.jsonl` (uma linha por decisão, acrescentada a cada jogada, sem `fsync`, `server/replay.py:222-231`);
  - numa cópia em memória (`ReplayRecorder.records`, `:180-188`);
  - numa cópia dentro de cada save (`engine/persistence.py:63-64`).
- **Quanto cresce.**
  - Uma decisão tem uns 80 bytes de JSON. A partida aleatória de 2.894 decisões deu cerca de 228 KB.
  - Partidas humanas citadas no código têm de 249 a 703 decisões (`server/shares.py:20-31`), ou seja, de 20 a 60 KB.
  - O arquivo dura 30 dias (`GOA2_REPLAY_TTL_DAYS`) e sobrevive ao fim da partida.
- **Quanto custa.** CPU. No Raspberry, refazer custa 0,82 s para montar a sessão vazia mais 18,4 ms por decisão: uns 5,4 s para 249 decisões (`server/shares.py:31-35`). Na memória, um processo inteiro do Python a mais enquanto refaz.
- **Dependências.** O rewind só funciona com o log de replay ligado (sem log: rejeitado com `no_replay`, `server/ws.py:758-761`) e com motor determinístico a partir da semente. O log inclui registros que o refazer tem de reproduzir:
  - `rollback`, que exige o mecanismo de desfazer durante o refazer;
  - `timer_timeout` e `input` com `"automatic": true`, que congelam o desfazer (`server/replay.py:753-834`).
- **Achado.** `build_session_from_setup` zera o relógio (`server/replay.py:443-448`). Assim, depois de um rewind ao vivo numa partida com tempo, a sessão nova fica **sem relógio**. Nada no caminho do rewind o restaura (`server/ws.py:764-771`). Os testes comparam o estado excluindo `clock` (`tests/server/test_override_replay.py:91-92`). **Não confirmado** se é intencional.

### 7.3 Outras funções que leem o log de replay

- o histórico de decisões (`server/routes_overrides.py:100-137`), que lê o arquivo a cada chamada;
- o índice da decisão no relatório de bug (`server/routes_bug_reports.py:47`);
- a verificação do replay em segundo plano no fim da partida (`server/result_logging.py:25`);
- o visualizador de administrador (`server/routes_replays.py`, com cache de 8 cursores);
- o compartilhamento (`server/share_bake.py`). O compartilhamento refaz a partida inteira em processo separado e grava grupos brotli em `data/shares/<token>/`.

## 8. Ciclo de vida da partida no servidor

- **Criação.**
  - Por `POST /games` ou pelo último `claim` do draft.
  - A semente é `int(uuid4().hex, 16)`, de **128 bits**. O `game_id` é o começo do mesmo uuid, 12 caracteres hexadecimais (`server/routes_games.py:102-104`).
  - O draft passa a moeda do primeiro time (`tie_breaker_team=state.first_team`, `server/routes_draft.py:123`).
  - A criação grava o save, o cabeçalho do replay e o log de texto.
- **Lobby e escolha de heróis.**
  - No draft, a escolha é feita por REST, com WebSocket só de leitura.
  - Na criação manual, o próprio formulário (`fe:src/components/pages/CreateGame.tsx`).
  - Lugares e posições iniciais: na rodada 1, turno 1, em PLANNING, cada herói sem carta pode mover a peça ou trocar com um colega por pedido e aceite (`engine/starting_positions.py`). Só a mudança aceita vai para o replay (`server/ws.py:543-544`).
- **Início.**
  - Sem tempo, a partida já nasce em PLANNING.
  - Com tempo, o relógio espera todos darem `SET_READY` (`WAITING_FOR_PLAYERS`, `server/time_control.py:85-137`).
  - Duas rodadas compartilhadas seguidas sem decisão humana suspendem a partida por inatividade (`automatic_turn_limit`, padrão 2, `domain/time_control.py:31`).
- **Bots ao vivo** (só `ludoroo-ai`; o frontend `master` não cria; `server/bots.py`):
  - Uma tarefa por partida.
  - O bot calcula numa cópia do estado, fora das travas, numa thread ou num processo de busca.
  - Aplica pela mesma sessão, grava e manda `STATE_UPDATE` a todos.
  - Espera 0,5 s entre jogadas quando há humano na mesa (`:83`, `:427-435`).
  - Responde pronto automaticamente (`:1043-1080`).
- **Fim.** `phase = GAME_OVER`, `winner` na `STATE_UPDATE` e na `ACTION_RESULT`. O replay é verificado em segundo plano (`server/result_logging.py:22-25`).
- **Persistência.**
  - **Não há banco de dados.**
  - Depois de **toda** mutação, o servidor grava o JSON inteiro de forma atômica em `data/games/<id>.json` (`server/registry.py:220-246`, `engine/persistence.py:29-85`). O arquivo leva: estado com a pilha de passos, tokens, nomes, a foto do desfazer, o log de replay e as especificações dos bots. Tem de 197 a 283 KB.
  - Também grava o log de replay (seção 7.2) e o log de texto mais JSON em `logs/games/<id>.log/.json` (`server/game_logger.py`).
  - Draft: só memória (`server/draft_registry.py:32-79`).
- **Restart.**
  - Recarrega todas as partidas não terminadas. Cada pedido pendente é refeito rodando a pilha (`engine/persistence.py:117-131`).
  - As terminadas ficam no disco até alguém acessar (`server/registry.py:248-281`).
  - Os prazos são retomados sem cobrar o tempo em que o servidor ficou fora (`server/time_control.py:796-819`).
  - As propostas de override abertas se perdem (`server/registry.py:57-62`).
- **Limpeza** (`server/app.py:45-89`, `server/registry.py:26-27`):

| O quê | Quando |
|---|---|
| partida em que ninguém entrou | apagada depois de 24 h; varredura a cada 5 min |
| partida sem mudança | apagada depois de 5 dias de `mtime` do save (`GOA2_GAME_TTL_DAYS`); varredura a cada hora |
| partida terminada e ociosa | sai da memória depois de 1 h |
| replay | apagado depois de 30 dias, exceto os presos a relatório aberto ou a compartilhamento |
| draft | **nunca** é retirado da memória: `DraftRegistry.remove` não tem quem chame |

- **Várias partidas e concorrência.**
  - Um único processo, um único laço de eventos, para todas as partidas.
  - O motor roda **dentro do laço**, sob a trava da partida. O código anota uns 17 ms por mudança (`server/workers.py:10`). Durante esse tempo, as outras mesas esperam.
  - Trabalho de segundos vai para o pool de 3 processos: rewind e compartilhamento.
  - Não há teto de partidas simultâneas além de 5 criações por hora por IP.
  - O registro procura token percorrendo todas as partidas (`server/registry.py:183-200`).

## 9. Funções que só o frontend usa (candidatas ao liga/desliga)

O treino roda pelo motor e pelo bot e não usa nenhuma destas (o bot usa `GameSession(..., create_rollback_snapshots=False)`, `automata/harness/game_runner.py`). A exceção é a visão por jogador, que **o bot também usa** (`automata/observation/projector.py:100`). Ela fica sempre.

| Função | O que guarda | Custo por partida no Python |
|---|---|---|
| Desfazer (foto) | 1 estado | 114-191 KB de JSON, mais o dicionário em memória; repetido no save |
| Log de replay | 1 linha por decisão (arquivo + memória + save) | uns 80 B por decisão; habilita rewind, histórico, compartilhamento e relatório de bug |
| Rewind por votação | nada; refaz do log | segundos de CPU e um processo enquanto refaz |
| Overrides (patch, unstick, pause, reveal_player) | a proposta aberta, em memória | pequeno; o esquema é fixo |
| Log de texto e JSON (`GameLogger`) | **lista em memória com tudo**: eventos, pedidos inteiros, tempos, conexões. O JSON é gravado no fim da partida (`server/game_logger.py:254-277`) | cresce sem teto durante a partida; cada pedido de upgrade entra inteiro (até 42 KB em 5×5) |
| Save a cada mutação | arquivo de 197-283 KB | uma escrita de disco por jogada (cartão SD no Pi) |
| Relógio e prazos | estado do relógio, uma tarefa por partida | pequeno |
| Espectador | 1 token e sockets sem limite | uma visão a mais por envio |
| PING e ponteiro | nada | repasse |
| Nomes, relatório de bug, compartilhamento, draft | arquivos e memória | pequeno; draft cresce sem teto |
| Verificação do replay no fim | nada | refaz a partida inteira em segundo plano |

## 10. Diferenças ludoroo-ai × main (`0f9f937`) que afetam o frontend

O diff de `server/` e de `domain/views.py`, `domain/events.py`, `server/visibility.py` e `domain/input.py` é pequeno (`git diff upstream/main ludoroo-ai`). **A API REST e o WebSocket que o frontend usa têm o mesmo formato.** As diferenças:

1. **`CHOOSE_ACTOR`: só os empatados respondem** (`server/errors.py:75-86`, `server/ws.py:413`, `server/routes_games.py:468`). Os efeitos no frontend:
   - o pedido continua indo para `team:COR`;
   - o frontend continua mostrando a escolha a todo o time (`fe:src/components/pages/GameView.tsx:465-469`);
   - um colega fora do empate que responder recebe `ERROR` "não é sua vez".

   É o item 1 de `docs/diferencas-de-regra.md`.
2. **NebKher ri sem perguntar.** O `CONFIRM_PASSIVE` "Laugh diabolically?" deixa de existir (`engine/steps/effects.py:789-824`). Item 3.
3. **Investidas e versão de regra 12** (`domain/rules_version.py`): a âncora da investida tem de ser alvejável. Item 2. As partidas novas nascem com `rules_version` 12 no replay.
4. **Menus mais curtos** (itens 4 a 9). O motor ensaia cada opção (`engine/probe.py`, novo) e não oferece:
   - ataque ou habilidade sem alvo;
   - magia sem efeito;
   - "repetir?" sem nada a repetir;
   - modo de "escolha um" sem alvo;
   - viagem rápida sem destino.

   O frontend só vê menos opções.
5. **Renascimento de lacaio refeito pede o lacaio de novo** (item 10).
6. **`revealed_to_chooser` nas opções de magia** (item 11). É uma chave a mais em `metadata`. Como `SELECT_CARD` só manda `{id, text}`, essa chave não chega ao frontend (`domain/input.py:247-250`).
7. **Caminho das minas aceita número** (item 12). Para um cliente que manda texto, nada muda.
8. **Só servidor, invisível ao frontend:**
   - `bots` no `POST /games`;
   - `bot_specs` no save;
   - `"automatic": true` no registro de input de bot;
   - bots prontos automaticamente;
   - aquecimento do pool de busca no início (`server/app.py:110-116`);
   - o servidor importa `automata`;
   - `Hex`, `Card` e `Token` mais rápidos de copiar.
9. **Memória.** A `ludoroo-ai` medida aqui ocupa 123 MB só para importar o servidor (x86-64). Medido com `rss.py` no diretório temporário. O `main` não foi medido.

## 11. O que o servidor Rust precisa ter

### 11.1 Lista objetiva

1. **Rotas REST da seção 2.1, com os mesmos caminhos, corpos, códigos e o formato `{"detail": ...}` dos erros.** Também:
   - o 429 com `Retry-After`;
   - os 201 nas criações;
   - o 204 nos `DELETE`;
   - as rotas de administração atrás de token.

   As rotas da 2.2 só se algum outro cliente precisar. O bot do treino não usa REST.
2. **WebSocket `/games/{id}/ws?token=`:**
   - fechamentos 4001, 4002, 4003 e 4004, com a mesma semântica;
   - um socket por token de jogador, com substituição;
   - espectadores sem limite;
   - `STATE_UPDATE` inicial sem eventos.
3. **Todas as mensagens das seções 3.2 e 3.3, com os mesmos nomes de campo.** Inclui o eco de `client_action_id` (com a validação do formato) e os limites de ritmo de `PING`/`POINTER`.
4. **A ordem da seção 3.4:** resposta ao autor, `STATE_UPDATE` do autor, depois a dos outros. Todas do mesmo estado, e os eventos de relógio na frente.
5. **`build_view` idêntico** (seção 4), por destinatário. Inclui `card_reveal`, `is_passable` e `is_facedown` das fichas, que o frontend não lê mas o bot e a paridade pedem. O relógio é extrapolado para o instante do envio.
6. **`input_request_for_viewer`, `awaiting_input_hero_ids` e `events_for_viewer` idênticos** (seções 4 e 5.3).
7. **O motor emite os 38 tipos de evento completos e na ordem da seção 5.4**, com as mesmas regras de emissão (seção 5.2).
8. **`InputRequest.to_dict` idêntico** (seção 6.1). Inclui:
   - as chaves de contexto no topo;
   - os ids `hex_q_r_s`;
   - os inteiros em `valid_options` de número;
   - `card_details` como o `model_dump` completo da carta do Python;
   - os **textos de prompt e de opção** iguais aos do Python.
9. **`request_id` estável enquanto o passo espera**, e outro id depois de resposta inválida.
10. **Desfazer com as mesmas âncoras, fronteiras e congelamentos.** O "Confirm your action." continua mesmo com a foto desligada.
11. **Rewind a partir do log** (se ligado), com o registro `ov_rewind` e `effective_indices`. Requer motor determinístico a partir da semente de 128 bits.
12. **Relógio:**
    - pronto e suspensão;
    - pausa por votação;
    - prazos com escolha automática: `HOLD`, depois `SKIP`, depois `PASS`, senão sorteio (`server/time_control.py:266-285`);
    - eventos `TIMER_EXPIRED`;
    - não cobrar o tempo de processamento (`stop_clock_for_accepted_decision`).
13. **Overrides.** As 19 operações. O `/overrides/schema` precisa de um JSON Schema com `properties[*].type` ou `anyOf` e `required`, porque o frontend monta o formulário a partir dele. O mais simples é servir o JSON que o Python gera hoje.
14. **Draft** com o mesmo `DraftView` e o WebSocket só de leitura.
15. **Persistência que sobrevive a restart.** O formato pode ser outro: o frontend não lê o save. Mais limpeza por TTL e 5 criações por hora por IP.
16. **Ping de WebSocket periódico** e, de preferência, `permessage-deflate`, como o uvicorn faz por padrão (**não confirmado** em produção).

### 11.2 Riscos de serialização

- **Nomes de campo e enums em texto.** O texto exato vale em todos os lugares. Os enums do domínio misturam maiúsculas (`"PLANNING"`, `"ATTACK"`, `"RED"`) e minúsculas (fichas: `"smoke_bomb"`, `"mine_blast"`; runas: `"axe"`; tipos de efeito: `"topology_split"`, `"immunity_enemy_actions"`). O frontend compara alguns literais:
  - `TOPOLOGY_EFFECT_TYPES` (`fe:src/utils/realitySplit.ts:6`);
  - `outcome === "BLOCKED"`;
  - `meta.team === "RED"`;
  - `GOLD_REASONS`.
- **Ids.**
  - Entidades: `"{prefixo}_{contador}"`, com **um contador só** para todas (`domain/state.py:305-312`): `minion_36`, `mine_12`, `smoke_bomb_40`, efeitos `eff_e_57`.
  - Heróis: `hero_<nome>`.
  - Cartas: ids fixos dos dados.
  - Como as seleções do log de replay guardam esses ids, refazer um log exige criar as entidades **na mesma ordem**. Para logs do próprio Rust basta ser consistente. Para logs do Python, é preciso a mesma ordem.
- **Chaves de objeto com aparência numérica.**
  - `rune_slots` usa `"1".."4"`.
  - `tiles` usa `"q_r_s"`, que pode começar com `-`.
  - Um objeto JS põe primeiro as chaves que parecem inteiros. A ordem de iteração do frontend então não é a do JSON nesses casos, mas isso já acontece com o Python.
  - Nos outros objetos, manter a ordem do Python é a escolha segura: o frontend itera `Object.values(view.teams)` e `Object.values(board.tiles)`.
- **`null` × ausente.** Há os dois casos:
  - chaves sempre presentes com `null`: os eventos e a maior parte da visão;
  - chaves omitidas quando falsas: `input_request`, `winner` e `hero_names` na `STATE_UPDATE`; `can_skip` e `can_rollback` no pedido.

  O frontend aceita ausente em quase tudo (`?? null`, `?? []`). Mesmo assim, copiar o padrão evita surpresa.
- **Números.**
  - `expires_at` e `created_at` são floats em segundos.
  - O relógio usa inteiros em milissegundos.
  - `x` e `z` do ponteiro são floats repassados.
  - A semente tem 128 bits. Ela aparece no `ReplaySummary.seed` (`fe:src/api/replay.ts:20`) e não cabe num `u64` nem num número exato do JS. Essa perda de precisão no JS já acontece hoje.
- **Textos com regex no frontend:**
  - prompts com "direction" e "line of spaces";
  - opções com "q-axis";
  - `"Confirm your action."`.

  Os 580 efeitos definem prompts próprios. Precisam ser copiados à letra.
- **Tamanho das mensagens.**
  - Visão de 90 a 130 KB por destinatário.
  - Pedido de upgrade sem filtro de até 42 KB em 5×5. Filtrado por destinatário, é menor.
  - O frontend não impõe limite.
  - O uvicorn aceita até 16 MiB de entrada por padrão. As mensagens do cliente são pequenas.

### 11.3 Memória no Raspberry Pi 4 de 1 GB

Medido no Python, em x86-64:

- **Processo.** 123 MB só para importar o servidor (`ludoroo-ai`); mais uns 1,1 MB por partida 5×5 recém-criada, sem foto nem logs.
- **Pool de processos.** É criado com `spawn`, e cada processo reimporta o motor. Pelo número acima, uns 100 MB cada. Com 3 processos, **cerca de 300 MB** (estimativa, não medido). No Pi de 1 GB, isso é o maior peso fixo do servidor de hoje.

Onde o Rust gasta memória por partida:

| Item | Python hoje | Rust |
|---|---|---|
| Estado | 197-283 KB em JSON; muito mais como objetos | uma estrutura compacta |
| Foto do desfazer | 1 estado | 1 cópia do estado; zero se desligado |
| Log de replay em memória | cresce por decisão | pode ficar só no arquivo, ou ser desligado |
| `GameLogger.events` | cresce **sem teto** até o fim da partida | limitar ou desligar |
| Drafts | nunca saem da memória | dar TTL |
| Envio | monta **todas** as mensagens antes de mandar: 10 jogadores × ~110 KB = ~1,1 MB por envio, mais 1 cópia para espectadores (`server/ws.py:306-323`) | serializar o tabuleiro uma vez e emendar nas visões; mandar uma por vez; ou limitar envios simultâneos |
| Buffers de socket | por conexão | limitar o que fica na fila de um socket lento; o Python não limita (**não confirmado**) |

Teto global: hoje só 5 criações por hora por IP e os TTLs. Para "zero estouro de memória", o Rust precisa de um teto explícito:

- de partidas carregadas;
- de espectadores por partida;
- de drafts.

O processo separado para rewind e compartilhamento pode virar uma thread com prioridade baixa, com a mesma cópia do motor.

## 12. Não confirmado

- A configuração do uvicorn e do Cloudflare em produção: ping de WebSocket, `permessage-deflate`, tempo de conexão ociosa.
- Se o `request_id` sobrevive ao restart. O código diz que sim (`engine/handler.py:85-89`); o comentário em `server/time_control.py:807-809` diz que não. Não testei.
- Se a perda do relógio depois do rewind (seção 7.2) é intencional.
- O peso real, no Pi, de cada processo do pool e do pool de busca da `ludoroo-ai`.
- Qual servidor a produção roda hoje. Segundo o `CLAUDE.md` raiz é o `main` do Pedro, num Raspberry atrás de um túnel do Cloudflare (`fe:worker/index.ts:1-5`). O commit exato em produção não está neste código.
