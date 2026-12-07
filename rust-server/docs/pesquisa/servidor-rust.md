# Desenho do servidor Rust

> Versão 1 · 07/12/2026 · primeira versão. Como o servidor Rust troca o FastAPI do Python sem o frontend `master` notar.

**Fontes.** Python de referência `ludoroo-ai` (`dc95744`, caminhos `py:` a partir de `src/goa2/`), frontend `master` (`973340e`), o motor Rust deste repo. O contrato (rotas, mensagens, visão, eventos, pedidos) está em [`contrato-frontend.md`](contrato-frontend.md) e não é repetido aqui: cito como "contrato N". **Conferido rodando** o servidor Python com os padrões do uvicorn e uma sonda (`tools/servidor/`, seção 7): tudo o que aparece como "medido". O que não conferi está marcado **não confirmado**. Nada foi baixado; nenhuma biblioteca de servidor foi compilada.

## Resumo

- **Um binário, uma tarefa por partida.** Cada partida é uma tarefa que é dona do estado e atende um comando por vez. Isso dá a ordem das mensagens do Python de graça e isola o erro de uma partida.
- **Cada comando é uma transação.** Copia o estado (1 µs, ~5 KB), aplica, e se o motor entrar em pânico a cópia volta e só o autor recebe `ERROR`.
- **A visão por jogador vai para a biblioteca do motor**, não para o servidor: é regra conferível contra o Python e o bot também a usa. Montada em pedaços, com o tabuleiro (80% dos bytes) pronto por mapa.
- **Guardar a partida = guardar o log de decisões.** Refazer do começo custa milissegundos no Rust, então o save de 210 KB por lance do Python some, e rewind, replay e reinício usam o mesmo caminho.
- **Tudo tem teto**: partidas na memória, conexões, filas, tamanho de mensagem, rascunhos de draft.
- **Bibliotecas:** tokio + axum + serde_json, e uma biblioteca de WebSocket com compressão a escolher por medição.

## 1. Bibliotecas

[`bibliotecas-rust.md`](bibliotecas-rust.md) cobre o motor e o bot; as do servidor estão aqui. Versões do crates.io em 07/12/2026. **Nenhuma está no cache local do cargo** (só `serde`, `serde_json`, `flate2`): a primeira compilação baixa tudo, e o alvo `aarch64-unknown-linux-gnu` com o seu linker também. Tempo de compilação e tamanho do binário: **não medidos**.

| Peça | Recomendo | Alternativa | Por quê |
|---|---|---|---|
| Tarefas e rede | `tokio` 1.54 (MIT), só `rt-multi-thread`, `net`, `time`, `sync`, `macros`, `signal` | `smol`; threads puras | É o padrão do ecossistema; axum e as bibliotecas de WebSocket rodam nele. No Pi: 2 threads de trabalho |
| HTTP | `axum` 0.8.9 (MIT), sem as features padrão que não usamos | `actix-web` 4.21 (outro runtime, padrões mais pesados); `hyper` 1.13 direto (mais código nosso) | Rotas, JSON e upgrade de WebSocket prontos sobre o hyper, do mesmo grupo do tokio |
| JSON | `serde_json` com `preserve_order` (já no repo) | `sonic-rs`, `simd-json` | A ordem das chaves sai como escrita; o custo do JSON some com a visão em pedaços (seção 4) |
| WebSocket com compressão | **medir na fatia F9**: `yawc` 0.5 (MPL-2.0, feature `axum`, permessage-deflate com `server_no_context_takeover`) contra `soketto` 0.8.1 (MIT/Apache, feature `deflate`) | o WebSocket do próprio axum (`tokio-tungstenite` 0.30), **sem compressão** | O uvicorn negocia permessage-deflate por padrão (medido: o handshake volta com a extensão). Sem ela cada `STATE_UPDATE` sobe de ~9,7 KB para ~90 KB no fio. `tungstenite`, `fastwebsockets` e `tokio-websockets` não comprimem |
| Compressão | `flate2` (já é dependência de teste) | — | Vem junto com a biblioteca de WebSocket |
| Aleatório do sistema (tokens, semente, lance por prazo) | `/dev/urandom` pela biblioteca padrão | `getrandom` | Linux e macOS têm o arquivo; zero dependência |
| Log do processo | `eprintln!` com nível, atrás de uma função | `tracing` | Sem dependência; troca-se depois sem mexer em quem chama |

Fora da primeira leva: `brotli` e `json-patch`, que só os replays compartilhados (`shares`, fatia F12) usam. TLS não entra: o túnel da Cloudflare termina o HTTPS.

**As fatias F1 a F8 usam o WebSocket do axum, sem compressão.** O navegador aceita (a extensão é opcional), e a troca de biblioteca fica atrás de um tipo nosso (`Socket`: `recv`, `send`, `close`), numa fatia só. Risco anotado: `yawc` é novo (121 estrelas no GitHub) e MPL-2.0 (pode ser usada sem abrir o nosso código; mudanças nela mesma teriam de ser publicadas); `soketto` não tem versão desde 12/2024 e usa os traits do `futures`, não os do tokio.

Alvos: `aarch64-unknown-linux-gnu` (Pi) e `aarch64-apple-darwin` (Mac) são Tier 1 do rustc; todas as bibliotecas acima são Rust puro sobre a libc, sem C para cruzar.

## 2. Forma do processo

### 2.1 Onde fica cada coisa

O `Cargo.toml` da raiz vira também um workspace (`[workspace] members = ["server"]`): o motor continua sendo o pacote da raiz, e **compilar ou testar o motor não compila tokio nem axum**. A linha de corte:

| Onde | O que | Por quê |
|---|---|---|
| Motor (`src/`), sem rede e sem relógio | `view.rs` (visão), `visibility.rs` (filtro de eventos e de pedidos), `session.rs` (resultado do comando, desfazer, `request_id`), `replay.rs` (aplicar um registro do log, refazer a partida), `clock.rs` (a conta do relógio, com o instante vindo de fora), `overrides.rs`, `starting_positions.rs` | Tudo isso tem um igual no Python e se confere com `cargo test` contra fixtures, sem subir servidor. O bot usa a visão |
| Servidor (`server/`), só entrada e saída | rotas, WebSocket, a tarefa da partida, o registro de partidas, tokens, relógio de parede, disco, limites | Não tem regra de jogo. Conferido pela sonda (seção 7) |

### 2.2 Uma tarefa por partida

```
conexão (1 tarefa de leitura + 1 de escrita)        tarefa da partida (dona de tudo)
  lê quadro ─ valida tamanho e JSON ─ Command ──►  fila de comandos (64)
                                                   select! { comando | prazo do relógio | prazo de proposta }
  fila de saída (4) ◄── Bytes já montados ───────  aplica no motor, monta as mensagens, try_send
```

- A tarefa é dona de `Game`, `State`, sessão (foto do desfazer, pedido em aberto), log, relógio, proposta de rewind e da lista de conexões. Ninguém mais toca neles: não há trava.
- **A ordem do Python sai sozinha.** O Python segura `outbound_lock` e depois `lock` para garantir "`ACTION_RESULT` ao autor, depois `STATE_UPDATE` ao autor, depois aos outros, tudo do mesmo estado" (contrato 3.4; medido na sonda). Com um comando por vez, não há como intercalar.
- **Socket lento não trava a partida.** O Python espera cada envio; aqui a tarefa faz `try_send` numa fila de 4 mensagens por conexão. Fila cheia = cliente atrasado: a conexão é fechada e o frontend reconecta e recebe o estado inteiro (ele já faz isso, contrato 3.5). É uma diferença de propósito, invisível numa rede normal.
- **Registro:** `HashMap<GameId, Slot>` atrás de um `Mutex` curto (só achar a fila da partida). Os tokens ficam num segundo mapa `token → (partida, lugar)`; o Python varre todas as partidas a cada conexão (`py:server/registry.py`, `resolve_token`).
- **Trabalho pesado:** refazer a partida para o rewind roda dentro da própria tarefa (milissegundos; o Python usa 3 processos à parte porque leva segundos). Só o "assar" de um replay compartilhado vai para `spawn_blocking`, um por vez.

### 2.3 O pânico de uma partida

1. **Comando como transação.** Antes de aplicar: `let antes = st.clone()`. A aplicação roda dentro de `std::panic::catch_unwind`. Em pânico: `st = antes`, o autor recebe `ERROR`, o processo registra partida, comando e a mensagem do pânico. Nada foi enviado nem gravado ainda, porque envio e log vêm depois da aplicação. O perfil de release fica com `panic = "unwind"` (o padrão).
2. **A tarefa morreu mesmo assim** (pânico fora da transação): quem a observa (`JoinHandle`) tira a partida do registro e fecha os sockets com 1011. Na reconexão a partida é refeita do log (seção 5.3).
3. **O que `catch_unwind` não segura:** estouro de pilha e falta de memória derrubam o processo. Daí os tetos da 2.4, a pilha de passos do motor ser um vetor e não recursão, e o reinício rápido: o processo sobe, lê os cabeçalhos dos logs e refaz cada partida no primeiro acesso.
4. **`not_ported!` é pânico**, e cai no item 1. O servidor só oferece herói pronto (`effects::hero_is_ready`), então não deve acontecer; se acontecer, a partida não anda naquele comando e as outras nem ficam sabendo.

Entrada inválida não é pânico: quadro acima do teto fecha a conexão com 1009; texto que não é JSON, JSON que não é objeto, campo de tipo errado e `type` desconhecido viram `ERROR` ao autor. No Python, JSON que não é objeto mata o laço do socket (exceção sem tratamento); responder `ERROR` é diferença de propósito. Os textos de erro que o frontend mostra são os do Python (contrato 3.3).

### 2.4 Tetos de memória

Os valores são propostas (decisão 5); cada um é uma constante com variável de ambiente.

| O quê | Teto | No estouro | Python hoje |
|---|---|---|---|
| Partidas na memória | 32 no Pi, 256 no PC | a parada há mais tempo e sem conexão sai da memória e volta do log no próximo acesso | sem teto |
| Partidas em disco | `GOA2_GAME_TTL_DAYS` + teto de criação por IP | a criação recebe 429 | TTL e limite por IP, iguais |
| Conexões por partida | 1 por jogador (a nova derruba a velha, 4002) + 16 espectadores | handshake recusado (403) | espectadores sem teto |
| Fila de saída por conexão | 4 mensagens | fecha a conexão lenta | espera o envio |
| Fila de comandos da partida | 64 | `ERROR` ao autor | sem fila |
| Quadro recebido | 64 KiB | fecha com 1009 | 16 MiB (padrão do uvicorn) |
| Mensagens por conexão | 30 por segundo | `ERROR`, depois fecha | só `PING` e `POINTER` têm limite |
| Log de decisões por partida | 50 mil registros (~5 MB) | a partida para de aceitar lances; uma partida longa medida tem ~2.800 | sem teto |
| Foto do desfazer | 1 por partida (~5 KB) | — | 1 por partida (53 KB no save) |
| Eventos coletados | levados a cada comando (`take_events`) | — | idem |
| Rascunhos de draft | 64, com validade de 24 h | o mais velho sai | **nunca saem** |
| Log de texto | arquivo, 1 MiB por partida, desligado por padrão | para de escrever | lista na memória **sem teto** |

**Orçamento no Pi** (o processo inteiro, com os bots, tem 200 MB: `bot-no-rust.md` 4.4). A parte do servidor, por estimativa a medir na fatia F9:

| Item | Conta | Total |
|---|---|---|
| Uma partida parada | estado ~5 KB + foto ~5 KB + log na memória (~100 bytes × 2.800) | ~0,3 MB |
| 32 partidas | | ~10 MB |
| Mensagens em trânsito de uma partida 4v4 | 8 jogadores × 4 na fila × ~40 KB próprios (o tabuleiro é compartilhado) | ~1,3 MB por partida ativa |
| Compressão por conexão | deflate sem janela entre mensagens: memória só durante o envio | ~0,3 MB por envio |
| Tabuleiros prontos, heróis, efeitos, binário | **não confirmado** | dezenas de MB |

A conta fecha com folga abaixo de 60 MB para o servidor, mas só o teste diz: a fatia F9 joga 8 partidas ao mesmo tempo pela sonda e lê o pico (`VmHWM`). O teste falha acima do teto.

## 3. Rotas e mensagens, e quem atende no motor

Formatos, campos e textos: contrato 2 e 3. Aqui, só a ligação. "Sessão" é a camada nova `session.rs` (seção 5.1), que embrulha as chamadas do motor.

### 3.1 REST

| Rota | Fatia | Quem atende |
|---|---|---|
| `GET /heroes/metadata` | F1 | `data::heroes()` filtrado por `effects::hero_is_ready`; `difficulty_stars` falta no `HeroDef` (seção 4.4) |
| `GET /drafts/maps` | F1 | os 6 nomes de `Board::builtin`, em ordem alfabética |
| `POST /games` | F1 | `state::create_game(Board::builtin(map)?, data::heroes(), red, blue, game_type, seed)`; semente de 128 bits do sistema; `st.events = Events::on()`; 201 com os tokens |
| `GET /games/{id}/spectator-token` | F1 | registro |
| `GET /overrides/schema` | F7 | JSON fixo exportado do Python (o `args_schema` é JSON Schema gerado pelo Pydantic; o frontend monta o formulário a partir dele) |
| `GET /games/{id}/overrides/history` | F5 | lido do log; o `label` passa pelo filtro de carta virada |
| `GET /drafts/modes`, `POST /drafts`, `/join`, `/team`, `/captain`, `/start`, `/action`, `/claim`, `PATCH /settings`... | F10 | `draft.rs` no servidor; o `claim` que completa cria a partida pelo caminho do `POST /games` |
| `POST /games/{id}/bug-reports` e as de administração de relatórios | F12 | disco, com teto de tamanho e de quantidade |
| `POST /games/{id}/share`, `GET /shared/{token}` e `/state`, `/replays/*`, `/shares/*` | F12 | `replay::rebuild` + visão com tudo revelado (`reveal_all`) |
| As da 2.2 do contrato (`GET /heroes`, `GET /games/{id}`, jogadas por REST) | F12, só as que alguém usar | sessão |

Erros: 404 `{"detail":"Not Found"}`, 405 com `allow`, 401 e 404 de partida com o texto do Python (medidos). O 422 de validação tem corpo `{"detail":[{"type","loc","msg","input"}]}` gerado pelo Pydantic: o Rust devolve o mesmo status e o mesmo formato, mas o texto de `msg` não será igual letra a letra. O frontend não o mostra: `detail` que não é texto vira uma frase genérica (contrato 2).

### 3.2 WebSocket da partida

Handshake: token válido → 101; inválido, de outra partida ou ausente → **HTTP 403 sem corpo** (medido). O contrato 3.1 diz que o servidor fecha com 4001/4003/4004; esses códigos não chegam ao navegador, porque o Python recusa antes de aceitar. Só o 4002 (conexão substituída) chega como código de fechamento. Ping do protocolo a cada 20 s, queda depois de 20 s sem pong (padrões do uvicorn).

| Mensagem do cliente | Fatia | Chamada | Resposta |
|---|---|---|---|
| (conectar) | F1 | `view::build` | `STATE_UPDATE` só para quem conectou |
| `GET_VIEW` | F1 | `view::build` | `STATE_UPDATE` só para o autor |
| `COMMIT_CARD` | F1 | `phases::commit_card` | `ACTION_RESULT` + `STATE_UPDATE` ao autor, `STATE_UPDATE` aos outros |
| `PASS_TURN` | F1 | `phases::pass_turn` | idem |
| `SUBMIT_INPUT` | F1 | confere `request_id` e de quem é a vez; `Sel` a partir do JSON; `engine::submit_input` + `process_stack` | idem |
| `UNCOMMIT_CARD`, `FINISH_PLANNING` | F11 | `phases::uncommit_card`, `phases::finish_planning` (**faltam no motor**) | idem |
| `ROLLBACK` | F4 | `session::rollback` | `ACTION_RESULT` `INPUT_NEEDED` + `STATE_UPDATE` a todos; o pedido volta com o `request_id` original da âncora (medido) |
| `PROPOSE_OVERRIDE` `family:"rewind"`, `VOTE_OVERRIDE`, `CANCEL_OVERRIDE` | F5 | a votação é do servidor; aprovado, `replay::rebuild` até `to` | `OVERRIDE_PROPOSED` / `_UPDATED` / `_RESOLVED` a todos; aplicado, `STATE_UPDATE` sem eventos |
| `PROPOSE_OVERRIDE` das outras famílias (`patch`, `unstick`, `pause`, `reveal_player`) | F7 | `overrides::apply` (19 operações) | idem; `PLAYER_LINK_REVEALED` só a jogadores |
| `SET_READY` | F6 | `clock.rs` | `READY_UPDATED` ao autor + `STATE_UPDATE` a todos |
| `STARTING_POSITION` (`op`: mover, pedir troca, responder, cancelar) | F11 | `starting_positions.rs` | `STARTING_POSITION_UPDATED` + `STATE_UPDATE` |
| `CHEATS_GOLD` | F11 | sessão | `ACTION_RESULT` sem `awaiting_input` + `STATE_UPDATE` |
| `PING` | F8 | nada no motor; confere se o alvo existe na mesa; descartado calado em RESOLUTION e LEVEL_UP (medido) | repassa a todos, inclusive ao autor |
| `POINTER` | F8 | nada no motor | repassa a todos menos o autor (medido) |
| espectador mandando qualquer outra | F1 | — | `ERROR "Spectators can only GET_VIEW"` |

Detalhes que a sonda mostrou e o contrato não traz:
- `STATE_UPDATE` tem as chaves nesta ordem: `type, view, input_request?, awaiting_input, winner?, hero_names?, events?, client_action_id?`; `events` some quando a lista é vazia. `ACTION_RESULT` sempre traz `events`, `input_request` (pode ser `null`) e `winner` (pode ser `null`).
- Erro **devolvido** pelo tratador (por exemplo "Decision already timed out") ainda manda `STATE_UPDATE` a todos; erro **levantado** (vez errada, fase errada, carta fora da mão) manda `ERROR` só ao autor.
- O JSON do fio é compacto e com acentos crus (`json.dumps(separators=(",", ":"), ensure_ascii=False)`, `starlette/websockets.py:174`), o que o `serde_json::to_string` também faz.
