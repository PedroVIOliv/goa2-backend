# Defeitos do servidor Python a corrigir

> Versão 4 · 08/12/2026 · defeitos 5 e 6: o WebSocket aceita JSON que não é objeto e a conexão cai, e os rascunhos de draft nunca saem da memória (achados na F10 do servidor Rust).
>
> Versão 3 · 08/12/2026 · defeito 4: `reveal_player` com `args` que não é objeto derruba a conexão (achado na F7 do servidor Rust).
>
> Versão 2 · 08/12/2026 · defeito 3: o histórico de decisões aceita o token de outra partida (achado na F5 do servidor Rust).
>
> Versão 1 · 07/12/2026 · primeira versão: link inválido e relógio depois do rewind, achados no desenho do servidor Rust.

Achados no servidor Python durante o desenho do servidor Rust (`docs/pesquisa/servidor-rust.md`). O Jonathan corrige no Python (decisão de 07/12/2026); o Rust já nasce com o comportamento certo. Lidos na `ludoroo-ai` (`f6e69c6`, `src/goa2` igual ao `dc95744`); falta conferir se a `main` do Python original tem o mesmo código.

## 1. Link de partida inválido: o frontend tenta reconectar sem parar

**O que acontece.** Com token inválido, de outra partida, ou partida que não existe, o servidor chama `websocket.close(code=4001|4003|4004)` **antes** de `websocket.accept()` (`src/goa2/server/ws.py:904-922`). No Starlette, fechar antes de aceitar recusa o handshake com **HTTP 403 sem corpo**: o código 4001/4003/4004 nunca chega ao navegador (medido com a sonda `tools/servidor/gravar_sessao.py`). O mesmo vale para o WebSocket do draft (`src/goa2/server/draft_ws.py:81-144`).

**Efeito no frontend.** O frontend trata 4001-4004 como finais: mostra "link inválido" e para (`goa2-frontend` `src/api/socket.ts:3-6`, `src/hooks/useGameSocket.ts:569-572`). Como recebe uma falha de conexão comum (código 1006), ele entra no laço de reconexão. **Não confirmado num navegador:** a conclusão vem do código do frontend e da resposta medida do servidor.

**Correção provável.** `await websocket.accept()` antes de `close(code=...)` nos três casos, no jogo e no draft. Teste: conectar com token inválido e conferir que o cliente recebe o fechamento com 4001.

**No Rust:** aceita e fecha com o código certo (decisão 3 do desenho do servidor).

## 2. Partida com relógio fica sem relógio depois do rewind por voto

**O que acontece.** O rewind refaz a partida do log (`rebuild_session_for_rewind`, chamado em `src/goa2/server/ws.py:764-771`). Quem monta a sessão nova, `build_session_from_setup`, zera o relógio de propósito (`src/goa2/server/replay.py:443-448`). O comentário diz que é para o replay não exibir um relógio inventado. Só que o rewind ao vivo usa a mesma função, e nada no caminho do rewind devolve o relógio. Resultado: a partida segue **sem controle de tempo** depois do rewind. Os testes comparam o estado sem o `clock` (`tests/server/test_override_replay.py:91-92`), por isso não pegam.

**Lido no código, não reproduzido.** Para reproduzir: criar partida com `time_control`, jogar alguns lances, aprovar um rewind e olhar `clock` no `STATE_UPDATE` seguinte (deve vir `null`).

**Correção provável.** No caminho do rewind, depois de refazer, recriar o relógio a partir do `time_control` da partida, com o tempo que cada jogador tinha no ponto de volta, ou ao menos com o tempo que tinha antes do rewind. Escolher qual é regra de produto.

**No Rust:** o relógio continua depois do rewind (decisão 4 do desenho do servidor).

## 3. Histórico de decisões aceita o token de outra partida

**O que acontece.** `GET /games/{game_id}/overrides/history` (`src/goa2/server/routes_overrides.py:100-138`) recebe o jogador pelo `PlayerDep`, que só confere se o token existe; a rota não confere se o token é **desta** partida. Ela responde o histórico inteiro e usa `player.hero_id` do token como quem está olhando para mascarar as cartas viradas. Com o token de outra partida em que o herói tenha o mesmo id de um herói desta (ex.: os dois jogos têm o Arien), o rótulo mostra as cartas viradas desse herói como se fosse ele olhando.

**Lido no código, não reproduzido.** Para reproduzir: criar duas partidas com um herói em comum, comprometer uma carta virada na primeira e pedir o histórico dela com o token desse herói na segunda.

**Correção provável.** Conferir `player.game_id == game_id` (ou o equivalente do `PlayerDep`) e responder 403 caso contrário.

**No Rust:** responde 403 (F5; a diferença está na lista do comparador, seção 7 do desenho do servidor).

## 4. `reveal_player` com `args` que não é objeto derruba a conexão

**O que acontece.** Em `create_proposal` (`src/goa2/server/overrides.py:96-100`) a família `reveal_player` faz `raw_args = data.get("args") or {}` e depois `raw_args.get("hero_id", "")`. Com `args` verdadeiro e que não é objeto (um texto, um número, uma lista com itens), `raw_args` não tem `.get` e sai um `AttributeError`. O tratador (`_handle_override_message`, `src/goa2/server/ws.py`) só captura `ValueError`, então a exceção sobe para o laço do WebSocket e a conexão do jogador cai, em vez de voltar um `ERROR` como todas as outras entradas malformadas da proposta.

**Lido no código, não reproduzido.** Para reproduzir: mandar `{"type": "PROPOSE_OVERRIDE", "family": "reveal_player", "args": "hero_arien"}` por um jogador.

**Correção provável.** Tratar `args` que não é `dict` como vazio (ou recusar com `ValueError("reveal_player requires a hero_id from this match")`), como já se faz com `args` ausente.

**No Rust:** responde `ERROR "reveal_player requires a hero_id from this match"` e a conexão segue (F7; diferença (h) dos overrides na seção 7 do desenho do servidor).

## 5. WebSocket com JSON que não é objeto derruba a conexão (partida e draft)

**O que acontece.** Os dois laços de leitura fazem `data = json.loads(raw)` e logo `data.get("type")` (`src/goa2/server/ws.py:976` na partida e `src/goa2/server/draft_ws.py:124` no draft) e só capturam `json.JSONDecodeError`. Um texto que é JSON válido mas não é objeto (`[]`, `null`, `7`, `"GET_VIEW"`) não tem `.get`: sai um `AttributeError`, a exceção sobe pelo laço e a conexão cai sem quadro de fechamento (o cliente vê 1006). Todas as outras entradas malformadas do mesmo laço voltam um `ERROR` e a conexão segue.

**Reproduzido no draft** (F10, `tools/servidor/gravar_draft.py`, conexões `dif-json-*`): mandar `[]`, `null`, `"GET_VIEW"` ou `7` pelo WebSocket de um rascunho fecha o socket com 1006. Na partida a F8 já tinha visto o mesmo na sonda `--sala`.

**Correção provável.** Depois do `json.loads`, `if not isinstance(data, dict)`: responder `{"type": "ERROR", ...}` e seguir.

**No Rust:** responde `ERROR` e a conexão segue (draft: o `ERROR` de somente leitura; partida: `"Message must be a JSON object"`; seção 7 do desenho do servidor).

## 6. Rascunhos de draft nunca saem da memória

**O que acontece.** `DraftRegistry.remove` (`src/goa2/server/draft_registry.py`) existe, mas nada o chama: nem a limpeza, nem o fim do draft, nem um tempo de validade. Cada `POST /drafts` guarda um `ManagedDraft` (estado, tokens e a lista de sockets) até o processo cair. O limite de criação por IP (5 por hora) só atrasa; um servidor que fica no ar semanas acumula todos os rascunhos, inclusive os que ninguém abriu de novo.

**Lido no código, não reproduzido.** Para conferir: `grep -rn "draft_registry.remove\|registry.remove" src/goa2` só acha o comentário de `bots.py`.

**Correção provável.** Um teto de rascunhos e uma validade (o Rust usa 64 e 24 h, `GOA2_MAX_DRAFTS` e `GOA2_DRAFT_TTL_HOURS`), com a limpeza periódica que as partidas já têm.

**No Rust:** igual ao Python por padrão (decisão 5: tetos de produto nascem desligados). Com `GOA2_MAX_DRAFTS` ou `GOA2_DRAFT_TTL_HOURS` ligados (sugestão para o Pi: 64 e 24 h), o mais velho sai no teto e o vencido deixa de existir (F10; teste de cada teto em `server/tests/draft.rs`).

## 7. Recursão sem fim na topologia com a NebKher (`RecursionError`)

**O que acontece.** Numa mesa com a NebKher no `narrow_passages` o Python estoura a pilha em `topology.py`: `hex_in_scope` → `distance` → `are_connected` → `_ignored_for_units` → `unit_ignores_effect_due_to_immunity`, que volta a consultar a topologia.

**Reproduzido** pelos mapas (caça do Takahide, `gravar_cobertura.py`): Widget, NebKher e Hanu contra Takahide, Emmitt e Bain, jogador `group`, sementes 900 e 901; 1 das 96 mesas. O gravador agora pula a mesa e conta as puladas.

**Correção provável.** Calcular a imunidade sem passar pela distância topológica (ou guardar o resultado durante a consulta), para que `are_connected` não dependa de si mesma.

**No Rust:** não trava (as aleatórias com a NebKher nos 6 mapas rodam até o fim). Sem partida de referência, o comportamento nessa situação não está conferido; ver "Não coberto" em `docs/construcao.md`.
