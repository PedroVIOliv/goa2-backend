# Desenho do servidor Rust

> Versão 9 · 08/12/2026 · F12 implementada: relatório de bug, link do replay (`POST /games/{id}/share`, `/shared/{token}[/state]`), visualizador e administração (`/replays*`, `/shares*`, `/bug-reports*`, só com `GOA2_REPLAY_API` ou `GOA2_ADMIN_TOKEN`); conteúdo igual ao do Python em 3.587 conferências (descomprimido, a cada posição de três partidas), páginas `/replays`, `/reports` e `/shared/<token>` do frontend `master` funcionando, sondas e log cruzado de antes iguais; assar um link de 1.648 decisões leva 2,4 s e 36 MB de pico (o Python, 22,6 s); ver a seção 8
>
> Versão 8 · 08/12/2026 · F11 implementada: `UNCOMMIT_CARD`, `FINISH_PLANNING`, `STARTING_POSITION` e `CHEATS_GOLD` (com `cheats_enabled` no `POST /games`), no log no formato do Python e refeitos pelo `replay`; conferidos por fixtures gravadas dos tratadores do Python (resposta, `STATE_UPDATE` de cada destinatário, `digest` e log, mensagem a mensagem) e pela sonda com `--prejogo`, 0 diferenças fora da lista da seção 7; o que mudou está na seção 5.5.
>
> Versão 7 · 08/12/2026 · F5 implementada: log de decisões em disco (formato do Python), reinício, teto de partidas na memória, rewind por votação e histórico; log cruzado nos dois sentidos, SIGKILL no meio da partida e sonda de rewind conferidos contra o Python, 0 diferenças fora da lista da seção 7; o que mudou está nas seções 5.2 e 5.3.
>
> Versão 6 · 08/12/2026 · F4 implementada: desfazer (`ROLLBACK`, `can_rollback`, congelar) conferido contra o Python pela sonda, sem `--sem-desfazer`, 0 diferenças fora da lista da seção 7; o que mudou está na seção 5.1.
>
> Versão 5 · 07/12/2026 · F1a implementada: visão por jogador e filtro de eventos conferidos contra o Python (CRC canônico e cru iguais, sonda sem `--sem-visao` sem diferença); o que mudou está na seção 4.5.
>
> Versão 4 · 07/12/2026 · F1b implementada: workspace e `server/`, sessão no motor, comparador; o que mudou na implementação está na seção 2.5.
>
> Versão 3 · 07/12/2026 · respostas 2 (o frontend não muda), 6 e 8 (opção A; bots de verdade e frontend `ludoroo-ai` no final).
>
> Versão 2 · 07/12/2026 · respostas do Jonathan na seção 9 (download, guardar, compressão, link inválido, relógio, tetos, o que nasce ligado).
>
> Versão 1 · 07/12/2026 · primeira versão. Como o servidor Rust troca o FastAPI do Python sem o frontend `master` notar.

**Fontes.** Python de referência `ludoroo-ai` (`dc95744`, caminhos `py:` a partir de `src/goa2/`), frontend `master` (`973340e`), o motor Rust deste repo. O contrato (rotas, mensagens, visão, eventos, pedidos) está em [`contrato-frontend.md`](contrato-frontend.md) e não é repetido aqui: cito como "contrato N". **Conferido rodando** o servidor Python com os padrões do uvicorn e uma sonda (`tools/servidor/`, seção 7): tudo o que aparece como "medido". O que não conferi está marcado **não confirmado**. Nas versões 1 a 3 nada foi baixado; a F1b (versão 4) baixou e compilou tokio e axum (medidas na seção 10).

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

Entraram na F12: `brotli` (os grupos do compartilhamento), `flate2` (o gzip de quem não aceita brotli e a estimativa do tamanho dos grupos) e `sha2` (o nome do índice partida → link, o mesmo do Python). `json-patch` **não** entrou: o diff RFC 6902 é próprio (só `add`, `remove` e `replace`, escrito direto como texto), porque a biblioteca monta uma árvore de operações por posição e o frontend só aplica o que já lê. TLS não entra: o túnel da Cloudflare termina o HTTPS.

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
  lê quadro ─ valida tamanho ─ Cmd::Text ───────►  fila de comandos (64)
                                                   select! { comando | prazo do relógio | prazo de proposta }
  fila de saída (8) ◄── texto já montado ────────  aplica no motor, monta as mensagens, try_send
```

- A tarefa é dona de `Game`, `State`, sessão (foto do desfazer, pedido em aberto), log, relógio, proposta de rewind e da lista de conexões. Ninguém mais toca neles: não há trava.
- **A ordem do Python sai sozinha.** O Python segura `outbound_lock` e depois `lock` para garantir "`ACTION_RESULT` ao autor, depois `STATE_UPDATE` ao autor, depois aos outros, tudo do mesmo estado" (contrato 3.4; medido na sonda). Com um comando por vez, não há como intercalar.
- **Socket lento não trava a partida.** O Python espera cada envio; aqui a tarefa faz `try_send` numa fila de 8 mensagens por conexão (era 4 no desenho; uma jogada manda até 2 mensagens a quem joga e o repasse de `PING` e `POINTER` soma outras). Fila cheia = cliente atrasado: a conexão é fechada e o frontend reconecta e recebe o estado inteiro (ele já faz isso, contrato 3.5). É uma diferença de propósito, invisível numa rede normal.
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
| Partidas na memória | **desligado** (`GOA2_MAX_GAMES`; o Pi liga o dele: 32) | **feito na F5:** a parada há mais tempo e sem conexão sai da memória e volta do log no próximo acesso; se todas têm conexão (ou o log está desligado), `POST /games` recebe 503 e a volta de uma partida fecha o WebSocket com 1013 | sem teto |
| Partidas em disco | **feito na F8:** `GOA2_GAME_TTL_DAYS` (5; 0 desliga) + `GOA2_CREATE_LIMIT_PER_HOUR` (5 por IP por hora) + `GOA2_REPLAY_TTL_DAYS` (30; 0 desliga) | a criação recebe 429 com `Retry-After`; a limpeza (a cada 5 min) tira do índice e apaga o `meta.json` da partida sem jogada há mais que o TTL (o log fica como replay, e é apagado só depois do TTL dos replays, salvo preso por relatório aberto ou link), apaga `meta.json` e log da que nenhum jogador abriu em 24 h e solta da memória a terminada e parada há 1 h | TTL e limite por IP, iguais |
| Conexões por partida | 1 por jogador (a nova derruba a velha, 4002) + espectadores (**desligado**; `GOA2_MAX_SPECTATORS`) | **feito na F8:** o espectador a mais é aceito e fechado com 1013 (`Too many spectators`); quem sai libera a vaga | espectadores sem teto |
| Fila de saída por conexão | 8 mensagens (`GOA2_OUT_QUEUE`) | **feito na F8:** fecha a conexão lenta (1013, `Try again later`); as outras conexões da partida seguem e a reconexão recebe o estado inteiro | espera o envio |
| Fila de comandos da partida | 64 (`GOA2_COMMAND_QUEUE`) | **feito na F8:** `ERROR` "Server busy, try again" ao autor, a conexão e a partida seguem | sem fila |
| Quadro recebido | 64 KiB (`GOA2_MAX_MESSAGE_BYTES`) | **feito na F8:** fecha com 1009 (`Message too big`); no teto exato passa, um byte acima fecha | 16 MiB (padrão do uvicorn) |
| Mensagens por conexão | 100 por segundo (`GOA2_MAX_MSGS_PER_SEC`, 0 desliga) | **feito na F8:** a primeira acima do teto recebe `ERROR` "Rate limit exceeded", o resto da janela é descartado calado; duas janelas de 1 s seguidas acima fecham com 1008 (uma pausa de 2 s zera a conta) | só `PING` e `POINTER` têm limite |
| Log de decisões por partida | 50 mil registros (~5 MB; `GOA2_MAX_LOG_RECORDS`, 0 desliga; **teste na F5**, `a_full_log_stops_taking_moves_but_the_game_still_comes_back`) | a partida para de aceitar lances (`ERROR` "Game log is full") e continua se refazendo; uma partida longa medida tem ~2.800 | sem teto |
| Proposta de rewind | 1 aberta por partida, 120 s (`GOA2_OVERRIDE_TIMEOUT_SECONDS`) | expira (`OVERRIDE_RESOLVED` com `expired`) | idem |
| Foto do desfazer | 1 por partida (~5 KB) | — | 1 por partida (53 KB no save) |
| Eventos coletados | levados a cada comando (`take_events`) | — | idem |
| Rascunhos de draft | 64, com validade de 24 h | o mais velho sai | **nunca saem** |
| Log de texto | **não existe no Rust (F8):** o log de decisões é o único registro da partida e já tem teto (a linha acima); o `GameLogger` do Python não é portado, então não há o que limitar. Se um dia entrar: arquivo, 1 MiB por partida, desligado por padrão | — | lista na memória **sem teto** |
| Replays refeitos ao mesmo tempo (F12) | 2 (`GOA2_REPLAY_JOBS`), em threads à parte, fora das tarefas das partidas | o pedido espera a vez | pool de 3 processos (`GOA2_HEAVY_WORKERS`), que o servidor só ocupa por dezenas de segundos numa partida longa |
| Links assados ao mesmo tempo (F12) | 1 por vez no processo; quem espera acha o link pronto (`bake_gate`) | espera | 1 produtor por partida (e os 3 processos acima) |
| Relatórios de bug (F12) | 10 por partida (como o Python), **5.000 no servidor** (`GOA2_MAX_BUG_REPORTS`, 0 desliga) e **64 KiB por pedido** (`GOA2_MAX_BUG_REPORT_BYTES`); título 120 e descrição 4.000 caracteres | 429 e 413 | só o das 10 por partida |
| Lista de replays (F12) | 10.000 arquivos (`GOA2_MAX_REPLAY_LIST`, 0 desliga), lidos em fluxo (a primeira linha e a contagem de linhas) | corta no teto | sem teto |

**Orçamento no Pi** (o processo inteiro, com os bots, tem 200 MB: `bot-no-rust.md` 4.4). A parte do servidor, por estimativa a medir na fatia F9:

| Item | Conta | Total |
|---|---|---|
| Uma partida parada | estado ~5 KB + foto ~5 KB + um contador do log (o log não fica na memória). **Medido na F5:** 50.848 bytes por partida carregada sem log, 52.031 com log (+1.183: caminhos, `meta`, cabeçalho); uma partida só no disco ocupa ~1,3 KB no índice | ~0,05 MB |
| 32 partidas | | ~10 MB |
| Mensagens em trânsito de uma partida 4v4 | 8 jogadores × 4 na fila × ~40 KB próprios (o tabuleiro é compartilhado) | ~1,3 MB por partida ativa |
| Compressão por conexão | deflate sem janela entre mensagens: memória só durante o envio | ~0,3 MB por envio |
| Tabuleiros prontos, heróis, efeitos, binário | **não confirmado** | dezenas de MB |

A conta fecha com folga abaixo de 60 MB para o servidor, mas só o teste diz: a fatia F9 joga 8 partidas ao mesmo tempo pela sonda e lê o pico (`VmHWM`). O teste falha acima do teto.

### 2.5 Como ficou a F1b (versão 4)

O que foi construído e o que ficou diferente do desenho acima:

- **Workspace.** `[workspace] members = ["server"]` no `Cargo.toml` da raiz; o motor continua sendo o pacote `goa2`. `cargo tree -p goa2` não lista tokio, axum nem hyper, e `cargo build`/`test` com `-p goa2` não os compilam. O perfil release segue com `panic = "unwind"` (`server/tests/panic.rs` lê o `Cargo.toml` e falha se aparecer `panic = "abort"`).
- **Bibliotecas.** `tokio` (rt-multi-thread, net, time, sync, macros, signal), `axum` 0.8 (`default-features = false`; http1, tokio, ws) e `serde_json` com `preserve_order`. Nenhuma outra biblioteca nova. O WebSocket é o do axum (tungstenite), **sem compressão**: o handshake não oferece `permessage-deflate`. `yawc` × `soketto` fica para a F9.
- **Módulos de `server/src/`.** `config` (variáveis de ambiente), `ids` (`/dev/urandom` para tokens e semente; `ping_id` que nunca falha), `registry` (partidas, tokens, criação, tabela de estrelas), `live` (a tarefa da partida), `rest`, `ws`, `lib.rs` (`app(registry) -> Router`) e `main.rs`.
- **A tarefa da partida** (`live::run`) é dona de `Game`, `State`, `Session` e da lista de conexões, e atende um `Cmd` por vez (`Join`, `Leave`, `Text`). `Live::handle` é pública: os testes a conduzem sem rede. Cada `COMMIT_CARD`, `PASS_TURN` e `SUBMIT_INPUT` é uma transação (`Live::mutate`): cópia de `State` e `Session`, aplicação dentro de `catch_unwind`; em erro ou pânico a cópia volta e só o autor recebe `ERROR`. Um laço só por conexão (`select!` entre a fila de saída, o socket e o ping de 20 s), em vez de uma tarefa de leitura e outra de escrita.
- **Sessão no motor** (`src/session.rs`): `Session { last_phase, seed, issued, request_id }` com `commit_card`, `pass_turn`, `submit` e `input_request`; devolve `SessionResult` (tipo, fase, vencedor, eventos, pedido) ou `CommandError`, cujo `Display` é o texto do Python. O `request_id` é derivado da semente e de um contador (determinístico, com os bits de uuid4); fica fora do `State`, então o bot de treino não paga nada. `selection_from_json` monta o `Sel` a partir do `selection` do JSON, conferindo contra as opções que o pedido ofereceu.
- **`PING` e `POINTER` entraram já na F1b** (a sonda os exercita): mesmas conferências do Python, o intervalo mínimo (450 ms e 60 ms) e o repasse. Ficou para a F8 o resto da sala.
- **Mensagens ainda não atendidas** (`SET_READY`, F6) recebem `ERROR "Message type not supported yet: X"`. `ROLLBACK` entrou na F4 (seção 5.1), a votação do rewind na F5 (5.3) e `UNCOMMIT_CARD`, `FINISH_PLANNING`, `STARTING_POSITION` e `CHEATS_GOLD` na F11 (5.5).
- **`POST /games`.** Valida no formato do Pydantic (422 com `type`, `loc`, `msg`, `input`), depois mapa (404), `game_type` (400) e heróis (400), nesta ordem, com os textos do Python. `time_control` e `bots` respondem 400 `... is not supported by this server yet` (F6, F13): melhor recusar do que ignorar. `cheats_enabled` liga o `CHEATS_GOLD` da partida (F11). Herói fora da lista de prontos responde 400 `Hero 'X' is not playable on this server yet`.
- **Listas diferentes das do Python, de propósito.** `GET /heroes` e `/heroes/metadata` trazem só os heróis prontos que estão na tabela de dificuldade (`Knight` e `Rogue`, peças de teste dos dados, ficam de fora). `GET /drafts/maps` traz os mapas de **uma faixa** (4 dos 6): `across_the_river` e `magma_and_ice` têm várias faixas e a partida pararia no `not_ported!` do empurrão de onda de várias faixas (`registry::MULTI_LANE_MAPS_PLAYABLE` vira `true` quando ele for portado). O comparador confere que cada lista do Rust é a do Python sem alguns itens, na mesma ordem.
- **Link inválido** (decisão 3): o servidor aceita o handshake e fecha com 4001 (`Invalid token`: token ausente ou desconhecido), 4003 (`Token does not match game`) ou 4004 (`Game not found`). O texto do motivo é o do desenho do contrato. Está na lista de diferenças do comparador (seção 7).
- **`can_rollback`** só entrou na F4 (seção 5.1); até lá o comparador rodava com `--sem-desfazer`.
- **`GOA2_TEST_SEED`**: semente decimal (até 128 bits) de toda partida criada, só para a sonda repetir no Rust a partida que gravou no Python. Com a semente fixa o `game_id` da primeira partida é o do Python; as seguintes recebem id sorteado.
- **Visão e filtro** (`src/view.rs`, `src/visibility.rs`): eram provisórios na F1b e a F1a os completou; ver a seção 4.5.

## 3. Rotas e mensagens, e quem atende no motor

Formatos, campos e textos: contrato 2 e 3. Aqui, só a ligação. "Sessão" é a camada nova `session.rs` (seção 5.1), que embrulha as chamadas do motor.

### 3.1 REST

| Rota | Fatia | Quem atende |
|---|---|---|
| `GET /heroes/metadata`, `GET /heroes` | F1 | `data::heroes()` filtrado por `effects::hero_is_ready`; `difficulty_stars` falta no `HeroDef` (seção 4.4). **Herói beta não entra** (decisão do Jonathan, 07/12: `is_playtest` do Python, hoje só a Cordelia, só é portado quando sair oficialmente): a resposta é a mesma com ou sem `?include_playtest=true` |
| `GET /drafts/maps` | F1 | os nomes de `Board::builtin` de **uma faixa**, em ordem alfabética (4 dos 6; ver 2.5) |
| `POST /games` | F1 | `state::create_game(Board::builtin(map)?, data::heroes(), red, blue, game_type, seed)`; semente de 128 bits do sistema (ou `GOA2_TEST_SEED`); `st.events = Events::on()`; 201 com os tokens. As recusas e os textos de erro desta fatia estão na 2.5 |
| `GET /games/{id}/spectator-token` | F1 | registro |
| `GET /overrides/schema` | F7 | JSON fixo exportado do Python (o `args_schema` é JSON Schema gerado pelo Pydantic; o frontend monta o formulário a partir dele) |
| `GET /games/{id}/overrides/history` | F5 | lido do log; o `label` passa pelo filtro de carta virada |
| `GET /drafts/modes`, `POST /drafts`, `/join`, `/team`, `/captain`, `/start`, `/action`, `/claim`, `PATCH /settings`... | F10 | `draft.rs` no servidor; o `claim` que completa cria a partida pelo caminho do `POST /games` |
| `POST /games/{id}/bug-reports` e as de administração de relatórios | F12 (feita) | `server/src/bugs.rs` (arquivo por relatório, o formato do Python) e `rest_bugs.rs`; a posição (rodada, turno, nº de decisões, herói) vem da tarefa da partida (`Cmd::Position`) |
| `POST /games/{id}/share`, `GET /shared/{token}` e `/state` | F12 (feita) | `shares.rs`: refaz o log uma vez (`replay::build` + `apply`), assa grupos de `keyframe` + patches em brotli, no layout do Python (`shares/<token>/g0000.json.br`, `.by-game`); `rest_replay.rs` serve os bytes do disco |
| `/replays`, `/replays/{id}`, `/replays/{id}/state`, `POST /replays/{id}/share`, `/shares`, `DELETE /shares/{token}`, `/bug-reports` (lista, `PATCH`, `DELETE`) | F12 (feita) | só existem com `GOA2_REPLAY_API` (aberto) ou `GOA2_ADMIN_TOKEN` (`Bearer`, comparação em tempo constante); `replay::rewind` com a visão `Viewer::All` (`reveal_all`) |
| As da 2.2 do contrato (`GET /games/{id}`, jogadas por REST) | F12, só as que alguém usar | sessão |

Erros: 404 `{"detail":"Not Found"}`, 405 com `allow`, 401 e 404 de partida com o texto do Python (medidos). O 422 de validação tem corpo `{"detail":[{"type","loc","msg","input"}]}` gerado pelo Pydantic: o Rust devolve o mesmo status e o mesmo formato, mas o texto de `msg` não será igual letra a letra. O frontend não o mostra: `detail` que não é texto vira uma frase genérica (contrato 2).

### 3.2 WebSocket da partida

Handshake no **Python**: token válido → 101; inválido, de outra partida ou ausente → **HTTP 403 sem corpo** (medido). O contrato 3.1 diz que o servidor fecha com 4001/4003/4004; esses códigos não chegam ao navegador, porque o Python recusa antes de aceitar. Só o 4002 (conexão substituída) chega como código de fechamento. Ping do protocolo a cada 20 s, queda depois de 20 s sem pong (padrões do uvicorn).

**No Rust (decisão 3, implementada na F1b):** o handshake é sempre aceito (101) e, se o link não vale, o servidor fecha em seguida com 4001 (`Invalid token`), 4003 (`Token does not match game`) ou 4004 (`Game not found`). Diferença de propósito, anotada na lista do comparador (seção 7); a sonda imprime o código recebido.

| Mensagem do cliente | Fatia | Chamada | Resposta |
|---|---|---|---|
| (conectar) | F1 | `view::build` | `STATE_UPDATE` só para quem conectou |
| `GET_VIEW` | F1 | `view::build` | `STATE_UPDATE` só para o autor |
| `COMMIT_CARD` | F1 | `phases::commit_card` | `ACTION_RESULT` + `STATE_UPDATE` ao autor, `STATE_UPDATE` aos outros |
| `PASS_TURN` | F1 | `phases::pass_turn` | idem |
| `SUBMIT_INPUT` | F1 | confere `request_id` e de quem é a vez; `Sel` a partir do JSON; `engine::submit_input` + `process_stack` | idem |
| `UNCOMMIT_CARD`, `FINISH_PLANNING` | F11 (feita) | `Session::uncommit_card`, `Session::finish_planning` sobre `phases::uncommit_card` e `phases::finish_planning` | idem |
| `ROLLBACK` | F4 (feita) | `Session::rollback` (`Live::mutate`, como as outras jogadas) | `ACTION_RESULT` `INPUT_NEEDED` + `STATE_UPDATE` a todos; o pedido volta com o `request_id` original da âncora (medido) |
| `PROPOSE_OVERRIDE` `family:"rewind"`, `VOTE_OVERRIDE`, `CANCEL_OVERRIDE` | F5 | a votação é do servidor; aprovado, `replay::rebuild` até `to` | `OVERRIDE_PROPOSED` / `_UPDATED` / `_RESOLVED` a todos; aplicado, `STATE_UPDATE` sem eventos |
| `PROPOSE_OVERRIDE` das outras famílias (`patch`, `unstick`, `pause`, `reveal_player`) | F7 | `overrides::apply` (19 operações) | idem; `PLAYER_LINK_REVEALED` só a jogadores |
| `SET_READY` | F6 | `clock.rs` | `READY_UPDATED` ao autor + `STATE_UPDATE` a todos |
| `STARTING_POSITION` (`op`: mover, pedir troca, responder, cancelar) | F11 (feita) | `Session::starting_position` sobre `starting_positions.rs` | `STARTING_POSITION_UPDATED` ao autor + `STATE_UPDATE` a todos |
| `CHEATS_GOLD` | F11 (feita) | `Session::cheats_gold` | `ACTION_RESULT` sem `awaiting_input` + `STATE_UPDATE`; a recusa devolvida (`ERROR`) também manda a `STATE_UPDATE` a todos |
| `PING` | F1b (adiantado) | nada no motor; confere se o alvo existe na mesa; descartado calado em RESOLUTION e LEVEL_UP (medido) | repassa a todos, inclusive ao autor |
| `POINTER` | F1b (adiantado) | nada no motor | repassa a todos menos o autor (medido) |
| espectador mandando qualquer outra | F1 | — | `ERROR "Spectators can only GET_VIEW"` |

Detalhes que a sonda mostrou e o contrato não traz:
- `STATE_UPDATE` tem as chaves nesta ordem: `type, view, input_request?, awaiting_input, winner?, hero_names?, events?, client_action_id?`; `events` some quando a lista é vazia. `ACTION_RESULT` sempre traz `events`, `input_request` (pode ser `null`) e `winner` (pode ser `null`).
- **Reconexão:** o socket novo do mesmo token derruba o antigo (4002) e recebe a `STATE_UPDATE` inteira, sem eventos. Nada é reenviado e o servidor não guarda fila para quem está fora.
- Erro **devolvido** pelo tratador (por exemplo "Decision already timed out") ainda manda `STATE_UPDATE` a todos; erro **levantado** (vez errada, fase errada, carta fora da mão) manda `ERROR` só ao autor.
- O JSON do fio é compacto e com acentos crus (`json.dumps(separators=(",", ":"), ensure_ascii=False)`, `starlette/websockets.py:174`), o que o `serde_json::to_string` também faz.

## 4. Visão por jogador

A visão ainda não existe no Rust. Ela vai para o motor (`src/view.rs`), porque é regra conferível e o bot a usa (contrato 9). Formato de cada campo: contrato 4.

### 4.1 Como montar

`view::build(game, st, viewer)` com `enum Viewer { Hero(u8), Spectator, All }` (`All` é o `reveal_all` do visualizador de administrador; nunca sai do jogo ao vivo). São 23 chaves, na ordem de `py:domain/views.py:88-130`. Medido numa `STATE_UPDATE` de jogador (1v1, forgotten_island, mediana de 89.557 bytes):

| Pedaço | Bytes | Igual para todos? | Como o Rust monta |
|---|---|---|---|
| `board.tiles` (572 casas) e `board.zones` | 72.428 | sim | **molde por mapa**, feito uma vez: o JSON pronto de cada casa com um furo no `occupant_id`. Por envio, só os furos são preenchidos |
| `board.entity_locations` | 472 | sim | uma vez por envio, na ordem do dicionário do Python (`Entity::rank`) |
| `teams` | 13.751 | não | cada herói em **duas** versões: a do dono (mão, baralho e cartas viradas inteiras) e a pública (`{count}`, só cartas à mostra). Confirmado em `py:domain/views.py`: a visibilidade só depende de "é o meu herói?" e da face da carta |
| `unresolved_cards`, `tokens`, `starting_position` | pequenos | não | por destinatário |
| o resto (fase, rodada, efeitos, marcadores, peças, `card_guess`, `card_reveal`, `time_control`, `clock`) | ~3.000 | sim | uma vez por envio |

A mensagem de cada destinatário é a concatenação dos pedaços; a do espectador é uma só para todos (`Bytes` compartilhado, como no Python). Entre duas visões seguidas do mesmo jogador (244 pares medidos) o tabuleiro só mudou em 13,5% das vezes: guardar o último tabuleiro montado é um ganho barato a mais.

**Em duas etapas, com medição entre elas.** A F1a montou tudo direto, com `json!` e `obj!` (certo antes de rápido), e conferiu. A F3 troca pelos pedaços e mede antes e depois. Custo que sobra, medido no PC com zlib: comprimir uma mensagem de 89 KB leva 1,16 ms no nível 6 (9,6 KB) e 0,29 ms no nível 1 (12,0 KB). A compressão roda na tarefa de escrita de cada conexão, fora da tarefa da partida. No Pi: **não medido** (fatia F9, que escolhe o nível).

### 4.2 O que esconder

Três filtros, todos em `src/visibility.rs`, espelhos de `py:server/visibility.py`, sobre uma função só: `card_visible_to(st, carta, viewer)`.

1. **Visão:** carta virada de outro herói não aparece; mão e baralho dos outros viram `{count}`; ficha virada vira `token_type: "mine"`, `name: "Mine"` para quem não é o dono.
2. **Pedido:** só quem pode responder o recebe (o herói, o time em `team:X`, ou cada um em `simultaneous`); no `UPGRADE_PHASE`, `players` é cortado para a entrada do próprio jogador. `awaiting_input` é público.
3. **Eventos:** o filtro do Python anda pela árvore do evento **já em JSON** e apaga (`null`) todo texto igual ao id de uma carta escondida do destinatário; em chaves com `card` ou `spell`, também nomes de carta, e compacta listas. O Rust faz igual, sobre a saída de `wire::event_json`, e não sobre o evento tipado: há textos que não são carta e batem com id de carta (`source: "alternative_timelines"` e `source: "ready_for_war"` são ids de ultimates), e o Python os apaga também. `GUESSED_CARD_REVEALED` e `CARD_REVEALED` passam inteiros. A visibilidade é a do estado **depois** do comando.

O `label` do histórico de overrides passa pelo mesmo filtro. **Teste de vazamento** (F1a, não depende do Python): nas partidas aleatórias, nenhuma mensagem para X contém, em nenhum texto, o id ou o nome de uma carta escondida de X.

### 4.3 Como conferir byte a byte

Pega carona nas partidas gravadas, que já comparam eventos e pedidos a cada decisão (`docs/construcao.md`, "Como conferimos"). A visão tem ~90 KB por jogador por decisão, então não dá para gravá-la inteira (uma partida daria ~750 MB):

- `tools/conferencia/trace_games.py --views` grava, a cada decisão, **dois números**: `"vh": [cru, canônico]`. É o CRC-32 dos bytes que cada destinatário receberia (cada herói na ordem da mesa, depois o espectador): `view`, `input_request` filtrado, `awaiting_input` e os eventos filtrados, com `now_ms` fixo. "Cru" é o JSON como vai no fio; "canônico" é o mesmo com as chaves ordenadas. `zlib.crc32` no Python e `flate2::Crc` no Rust (já é dependência de teste): nenhuma biblioteca nova. Custa ~20 bytes por decisão.
- A cada 600 decisões da primeira partida de cada execução (`--views-full 600`, `--views-full-games 1`) vai também a visão inteira de cada destinatário (`vf`), para o `cargo test` mostrar a diferença campo a campo sem precisar do Python. Todas as fixtures juntas ficam abaixo de 20 MB (16,2 MB em 42 arquivos; eram 10,2 MB em 41).
- `tools/conferencia/dump_view.py --trace X --game N --decision D` refaz a partida no Python até a decisão D e imprime as visões, para qualquer outro ponto (`--out` escreve uma por destinatário, `--raw` também na ordem de chaves do Python). O teste do Rust escreve as dele com `VIEW_DUMP=pasta`, na primeira divergência ou na decisão de `VIEW_DUMP_AT=n`.
- **Regra do teste:** o canônico diferente falha (é o que o frontend lê). O cru diferente com o canônico igual é só ordem de chaves. Arien × Brogan bateu inteiro nos dois, então `RAW_VIEW_STRICT` está ligada em `tests/trace.rs` e a ordem das chaves também falha.
- As gravadas são 1v1. Entraram 2 partidas 2v2 (`arien-rowenna-brogan-misa`, sementes 1 e 2: Arien e Rowenna × Brogan e Misa), para o `{count}` de aliado, o pedido de time e o `CHOOSE_ACTOR`.

Onde o byte pode sair diferente: ordem das chaves (o `serde_json` já está com `preserve_order`: sai como escrita), número não inteiro (na sessão medida, **nenhum** na visão, nos eventos ou nos pedidos; só o `x` do `POINTER`, que é repasse) e o relógio (instante fixo no teste). O resto das armadilhas está no contrato 11.2.

### 4.4 O que o motor ainda precisa ganhar

O motor já entrega eventos, pedidos, erros como `Result` e os dados embutidos. Falta, conferido por busca no código:

| O quê | Fatia |
|---|---|
| `view.rs` e `visibility.rs` inteiros (4.1 e 4.2) | F1a (feito) |
| Carta na visão: a versão completa e a mascarada (`current_*`), com `effective_initiative`, `is_active`, `spell_rank`; `wire::card_json` hoje devolve `is_active_base`, `enraged_active_override` e `metadata` com valor padrão | F1a (feito) |
| `difficulty_stars` e `title` no `HeroDef` (existem em `data/heroes.json`) | F1a (feito) |
| `Sel` a partir do JSON da `selection` (hoje só em `examples/regua.rs` e nos testes) | F1b |
| `session.rs`: tipo do resultado (`INPUT_NEEDED`...), vencedor, `request_id` e `can_rollback` na ordem das chaves do Python, foto e `rollback()` | F1b (resultado), F4 (desfazer, feito) |
| Congelar o desfazer por fora (lance automático): `Session::freeze_rollback` | F4 (feito; quem chama é a F6, o relógio, e a F13, os bots) |
| `replay.rs`: aplicar um registro do log | F5 |
| `uncommit_card`, `finish_planning`, posições iniciais, trapaças (`cheats_enabled`, moedas) | F11 (feito) |
| As 19 operações de override e o resumo delas | F7 |
| `upgrade_reveal_snapshot` (itens na visão durante o upgrade) | F1a (feito) |

Fora do desenho por enquanto: `controlled_hero_id` (Hanu, não portado) e tudo o que é só da Cordelia (`card_reveal` vai sempre `null`).

### 4.5 O que a F1a entregou e o que a F3 precisa saber

**Feito (07/12/2026).** `view.rs` e `visibility.rs` inteiros, a carta completa e a mascarada, `difficulty_stars` e `title` no `HeroDef`, `upgrade_reveal` no `State` (a foto dos itens de antes do upgrade, numa caixa de 8 bytes: o `State` foi de 640 para 648 bytes). A conferência: o CRC canônico e o cru batem em todas as decisões das partidas gravadas dos heróis prontos (as 42 fixtures, inclusive as 2 de 2 contra 2), `tests/leak.rs` passa, e a sonda de 300 decisões (3 conexões, 1.520 quadros do Python) bate **sem** `--sem-visao`, com 0 diferenças fora da lista da seção 7. A visão só roda no servidor e na conferência: o treino não a chama.

**Para a F3 (visão em pedaços):**
- **A forma pronta.** `view::build_with(game, st, viewer, &mut dyn Pieces)` monta a visão pedindo o tabuleiro e cada herói a um `Pieces` (`board`, `hero(h, own)`). `Full` os monta de verdade (é o que `build` usa); `tests/trace.rs` põe uma marca no lugar e junta o CRC de pedaços já prontos com `Crc::combine`. A F3 pode trocar `Full` por um `Pieces` que devolve bytes guardados.
- **Do que cada pedaço depende.** O tabuleiro só muda com quem está em cada casa (`st.occupant`) e a ordem de `st.board_order()`; é igual para todos os destinatários. A visão de um herói depende de `own` (dono ou não) e só dele: a lista de cartas com o estado e a face (`CardInst`), a mão, o descarte, o que foi jogado, a carta do turno, ouro, nível, itens, quais cartas têm efeito ativo (`ActiveEffect::source_card`) e os itens de `upgrade_reveal`. A chave exata está em `HeroKey` (`tests/trace.rs`); com ela o cache do teste dá o CRC igual ao do Python em todas as mensagens. Metade das consultas por herói refaz o pedaço (Arien × Brogan: 4.675 refeitos em ~9.600 consultas, porque a mão, o descarte ou a carta do turno mudam quase a cada decisão). O ganho do teste veio do tabuleiro (igual para todos) e de montar o herói uma vez por `own`, e não uma vez por destinatário: Arien × Brogan foi de 6,0 s para 4,4 s de cpu, contra 1,15 s sem visão nenhuma.
- **O resto da visão** (fase, rodada, efeitos, `unresolved_cards`, fichas, `starting_position`) é pequeno (~3 KB) e vai montado a cada vez.
- **Armadilha do `json!`.** Um valor que não é literal passa de novo por `to_value`: uma cópia profunda. `view.rs` usa a macro `obj!` (mapa com capacidade certa e `Value::from`, sem cópia). Trocar `obj!` por `json!` num pedaço grande volta a custar caro: foi o que mais pesou na primeira versão da visão.
- **A ordem das casas do tabuleiro** (`board.tiles`) fora das zonas não é a de `py_order`: o Python itera `holes | padding_hexes`, um `set` do CPython 3.14. `py::union_order` imita a inserção, o redimensionamento e a união (`set_merge`) do CPython, e `board.rs` o usa. Sem isso o CRC canônico bate mas o cru, não.
- **Filtro de eventos** (`visibility::events_for`): só `metadata` é mexido; todo texto igual ao id de uma carta escondida do destinatário vira `null`; embaixo de uma chave com `card` ou `spell` no caminho, o nome de carta escondida também; os `None` saem das listas dessas chaves. `TOKEN_PLACED` de mina virada que o destinatário não pôs (o espectador não pôs nenhuma) ganha `token_type: "mine"`. Vale o estado **depois** do comando, como no Python.
- **Modelado como constante** (não há herói pronto que o use): `split_axis`, `split_value` e `named_color` do efeito (`null`, `0`, `null`) e os marcadores na visão (comentário `ponytail` em `view.rs`). `card_reveal` vai sempre `null` (Cordelia, beta). O primeiro herói que precisar disso confere pelo CRC: a falha aponta o campo.
- **Teste de vazamento** (`tests/leak.rs`, de 7 a 12 s conforme a carga): 12 partidas aleatórias (metade 2 contra 2), todos os destinatários a cada decisão, 14 mil decisões e 58 mil mensagens, nenhuma com o id ou o nome de uma carta escondida. Um id que só aparece dentro do texto de outra carta (`melee`, `control`) e as chaves (`time_control`) não contam; o tabuleiro é conferido uma vez contra todas as cartas. Mutação conferida: mostrar a mão do herói 0 aos outros faz o teste falhar na primeira decisão. Desligar o filtro de eventos **não** faz falhar: nas partidas aleatórias nenhum evento leva, no instante do envio, o id de uma carta ainda escondida; esse filtro é conferido pelo CRC contra o Python (os eventos entram na mensagem).

## 5. O que é só do jogo ao vivo

Cada função é uma opção da partida (`GameOptions`, escolhida na criação) e mora **fora do `State`**: o treino chama `submit_input` direto, nunca cria uma sessão, e por isso não paga nem um byte. O motor só tem a chave que já existe (`st.events`).

| Função | Ligada guarda | Desligada |
|---|---|---|
| Eventos | a lista até o `take_events` de cada comando | `st.emit` não monta nada (já é assim) |
| Desfazer (`GameOptions::undo`) | 1 cópia do `State` (~5 KB, numa `Arc`) + o `request_id` da âncora | nenhuma cópia; `ROLLBACK` responde `"No rollback snapshot available"`; `can_rollback` nunca aparece |
| Log de decisões | 1 linha por decisão no arquivo (~90 bytes) e, na memória, **só um contador** (o conteúdo se lê do arquivo quando alguém pede: rewind, histórico) | nada: nem arquivo, nem memória; sem ele não há rewind, histórico, compartilhamento nem volta depois de reinício (`GOA2_REPLAY=0`) |
| Rewind | nada (refaz do log) | recusado com `no_replay`, como no Python |
| Relógio | o estado do relógio e um prazo na tarefa da partida | `clock: null`; nenhum temporizador |
| Log de texto | arquivo com teto | nada |

### 5.1 Desfazer

**Feito na F4 (08/12/2026).** `Session { undo: bool, photo: Option<Arc<Photo>> }`, com `Photo { state, request_id, owner }` (`src/engine/session.rs`). A foto é `st.clone()` quando chega o primeiro pedido acionável do dono do turno (a âncora, contrato 7.1), depois de `take_events` (sem eventos dentro), com o `request_id` do pedido. Fica numa `Arc` porque não muda depois de tirada: a transação de cada comando (`Live::mutate`) copia a sessão sem copiar o estado. `Session::manage_rollback` é a tradução de `GameSession._manage_rollback` (congelado, fronteira, pedido de outro jogador, dono que mudou, `ConfirmResolutionStep` que só herda foto); `Session::rollback` confere quem pode (`_handle_rollback`), devolve a foto, roda a pilha de novo e põe de volta o `request_id` da âncora e `can_rollback`. A foto continua depois do `ROLLBACK`, para voltar de novo.

- **`can_rollback` mora no `Request`** (`Request::can_rollback`, ao lado de `can_skip`), como no Python, e `wire::request_json` o escreve logo depois de `player_id` e `can_skip`. Um `bool` a mais num campo que já tinha folga: o `State` continua com 648 bytes.
- **A marca de fronteira.** O motor (`engine::manage_rollback`) põe `rollback_reanchor_pending` num pedido a outro jogador e a tira no pedido de ação do dono; a sessão precisa saber se ela estava de pé antes disso (uma mina disparada ou um palpite revelado derruba a foto de antes). `process_stack_anchored` devolve isso; `process_stack` (o treino) é o mesmo laço com a pergunta desligada em tempo de compilação (`run_stack::<false>`). Só o palpite revelado do Bain (`RevealAndResolveGuessStep`, lote 6) a põe por dentro hoje; a mina (Min) e a carta revelada da Cordelia ainda não existem no Rust.
- **Opção por partida.** `GameOptions { undo }` (`Default`: desligado, é o que o motor entrega ao treino); o servidor liga por padrão como o Python (`GOA2_UNDO=0` desliga). Desligado, `manage_rollback` sai na primeira linha.
- **Congelar.** `Session::freeze_rollback(st)` põe `rollback_frozen` e descarta a foto, como `_freeze_rollback_for_bot_input` e o relógio do Python. Ninguém chama ainda: o relógio é a F6 e os bots a F13. O `ConfirmResolutionStep` do dono se completa sozinho enquanto a marca estiver de pé, e o motor a apaga no fim da resolução do herói.
- **REST.** `POST /games/{id}/rollback` **não** foi feito: o frontend `master` não chama nenhuma rota REST de jogada (contrato 1 e 2.2); entra na F12 se alguém usar.
- **Conferido** por `tests/rollback.rs` (a foto não muda o jogo; voltar e responder de novo dá o mesmo fim de partida; congelar nega e não oferece), por `server/tests/live.rs` (a mensagem `ROLLBACK` de ponta a ponta, ligado e desligado) e pela sonda com `--rollback-a-cada` (seção 7).

**Cuidado conhecido:** o pedido `"Confirm your action."` é do motor e fica mesmo com o desfazer desligado. O bot responde a ele e as partidas gravadas o comparam.

### 5.2 Log de decisões, guardar e reiniciar

O log tem o formato do Python: cabeçalho `setup` com a semente de 128 bits e uma linha por registro (`commit`, `input`, `rollback`, `timer_timeout`, `ov_rewind`...), em `replays/<id>.jsonl`. Manter o formato permite conferir nos dois sentidos (seção 7).

**O log é o save.** O Python regrava o estado inteiro a cada lance (medido: 210.736 bytes, 81 vezes numa sessão de 81 lances). O log da mesma sessão tem 7.916 bytes. No Rust, refazer uma partida de 2.800 decisões custa na casa de 10 ms (3,2 µs por decisão na régua). Então:
- por lance, o servidor acrescenta uma linha ao log (sem `fsync`, como o Python);
- ao lado, `games/<id>.meta.json` com tokens, nomes e opções, escrito na criação e na primeira entrada;
- no reinício, lê os meta; cada partida é refeita do log no primeiro acesso. O mesmo caminho serve à partida que saiu da memória pelo teto (2.4).

**Feito na F5 (08/12/2026).** Peças: `src/engine/replay.rs` (motor: `build`, `apply`, `effective_indices`, `restore`, `rewind`; `Session::advance`), `server/src/store.rs` (arquivos), `registry.rs` (índice e volta), `live.rs` (grava, votação, rewind, histórico), `overrides.rs` (a proposta), `history.rs` (o histórico).
- **Log.** O cabeçalho sai com as chaves na ordem do Python (`v,type,game_id,map,red,blue,game_type,cheats,seed,tie_breaker_team,player_names,rules_version,time_control,engine,created_at,ts`) e `tie_breaker_team: null` (como o Python: sem draft, a moeda sai da semente). A semente de 128 bits é lida e escrita por tipo (`u128` em `serde`): o `Value` do `serde_json` não carrega número acima de `u64`, e o teste `a_128_bit_seed_survives_the_header` fecha a pergunta da seção 10. Um registro por lance aceito (`commit`, `pass`, `input`, `rollback`, `ov_rewind`), com a rodada e o turno de **antes** do lance, gravado depois de o motor aceitar e **antes** do envio, abrindo, acrescentando e fechando o arquivo a cada linha (sem `fsync`; uma partida parada não segura descritor). Erro de disco não derruba a partida: o log para, o servidor avisa, e o rewind passa a ser recusado (refazer do arquivo daria outra partida).
- **`meta.json`:** `{version, game_id, heroes (ids na ordem da mesa), player_tokens {token: hero_id}, spectator_token, hero_names, created_at, joined, undo}`. Gravado na criação (o log primeiro, o `meta` depois, por troca de arquivo) e na primeira entrada de um jogador (`joined`).
- **Reinício.** `Registry::new` lê os `*.meta.json` (os que não leem são avisados e pulados, nunca apagados) e põe cada partida no índice como `Unloaded`: os tokens valem na hora, a subida com 1.000 partidas no disco leva ~100 ms e o índice ~1,3 KB por partida. O primeiro acesso (WebSocket ou histórico) refaz do log em `spawn_blocking` com `catch_unwind`: lê, **descarta uma última linha sem `\n`** (queda no meio da escrita; o arquivo é cortado ali) e chama `replay::restore`. O `request_id` aberto volta **igual**: o id é derivado da semente, de um contador de pedidos e do `epoch` (o número de `ov_rewind` do log). Depois de um rewind os ids são todos novos, como o `uuid4` novo do Python, e iguais de novo em qualquer reinício seguinte.
- **Teto `GOA2_MAX_GAMES`.** Cada partida está em um de três lugares (`Slot`): `Live`, `Unloaded` ou `Broken`. Subir e descer passam por uma porta assíncrona (`admission`), então duas voltas da mesma partida não correm juntas. No teto, o registro escolhe entre as sem conexão a parada há mais tempo e manda `Cmd::Evict`: a tarefa só aceita se está sem conexão, sem proposta aberta e com a fila vazia; aceitando, fecha a fila e termina, e o registro marca `Unloaded` (com guarda de geração, para o aviso de queda de uma tarefa velha não desfazer a nova). Quem ainda tinha a fila antiga pede de novo ao registro (o WebSocket tenta até 3 vezes). Se nenhuma pode sair, a criação recebe 503 e o WebSocket fecha com 1013.
- **Log que não se refaz** (regras de outra versão, herói não portado, `time_control`, registro que o motor recusa, arquivo danificado): a partida fica `Broken` com o motivo, até o servidor reiniciar. O WebSocket recebe um `ERROR` com o motivo e fecha com 1011; o histórico responde 500 com o motivo; as outras partidas seguem, e a recusa não se repete a cada acesso (não refaz de novo). O teste é `a_log_that_cannot_be_replayed_marks_only_that_game`.
- **Configuração:** `GOA2_REPLAY` (padrão **ligado**; 0 desliga), `GOA2_REPLAY_DIR` (`data/replays`), `GOA2_SAVE_DIR` (`data/games`), `GOA2_MAX_LOG_RECORDS`, `GOA2_OVERRIDE_TIMEOUT_SECONDS`, `GOA2_MAX_GAMES`. O `Config::default()` da biblioteca deixa o disco desligado, para os testes não escreverem na pasta de trabalho.
- **Medido (PC, cpus 4-7,12-15):** **94 bytes por decisão** no arquivo (377.787 bytes em 4.001 linhas, partida de 4.000 decisões com `--varia`; teto de 50 mil registros = ~4,7 MB). **Refazer 4.000 decisões** (ler o arquivo, `replay::restore` com eventos ligados): **60 ms** de relógio, pico de 10 MB, ~15 µs por decisão (o `refazer_log`, cpu 5); é o custo do primeiro acesso a uma partida que saiu da memória. **Memória por partida carregada** (1.000 partidas criadas num processo de base 6,6 MB): 50.848 bytes com `GOA2_REPLAY=0` e 52.031 com o log ligado (+1.183: caminhos, `meta` e a contagem; o conteúdo do log não fica na memória). **Partida só no disco:** ~1,3 KB no índice (1.000 partidas: 7,9 MB de processo, subida em 101 ms); os dois arquivos de uma partida nova têm 351 e 319 bytes.

Não há serialização do `State` no jogo ao vivo. **O porém:** refazer depende de as regras não terem mudado desde que a partida foi jogada. Uma versão nova do servidor com regra corrigida pode não conseguir refazer uma partida em andamento (ticket `.scratch/motor-rust/issues/09`, aberto). O Python sofre menos disso, porque guarda o estado; é a decisão 1.

### 5.3 Rewind por voto

A votação (uma proposta por vez, mais da metade dos conectados, 120 s) é do servidor. Aprovado: refaz do log até `to` dentro da própria tarefa, troca a sessão, acrescenta `ov_rewind` (o log nunca é cortado) e manda `STATE_UPDATE` sem eventos. Refazer precisa reproduzir os `rollback` (o desfazer fica ligado durante o refazer) e os lances automáticos (que congelam o desfazer).

**Feito na F5.** A proposta é a do Python (`overrides.py`, `ws.py`): os eleitores são os jogadores **conectados** quando ela abre (espectador não conta), o proponente já vota sim, passa com `len(eleitores) // 2 + 1` votos, é reprovada quando a maioria deixa de ser alcançável, e vence em 120 s como recusa (`expired`). As mensagens e a ordem das chaves são as do Python (`OVERRIDE_PROPOSED`, `_UPDATED`, `_RESOLVED`, também para o espectador), assim como os erros (`Another override proposal is already open`, `Rewind target N out of range 0..M`, `Proposer must be a connected player`, `No matching open proposal`, `Only the proposer may cancel an override proposal`, `Only players connected at proposal time may vote`) e o `bool(approve)` do Python no voto. O prazo está no `select!` da tarefa da partida (o relógio da F6 entra no mesmo `select!`, com um prazo só: o menor dos dois).

Aprovado, o servidor refaz do log **sem tocar na partida** (`replay::rewind`: `to` = o estado depois dos primeiros `to` registros crus, resolvendo os `ov_rewind` antigos); só se refez, grava o `ov_rewind` (`r`, `t`, `hero` do proponente, `voters` e `to`; o log nunca é cortado) e então troca `game`, `st` e `session`. Manda `OVERRIDE_RESOLVED` e depois a `STATE_UPDATE` sem eventos a todas as conexões. Qualquer falha antes da troca (sem log: `no_replay`; arquivo ilegível, regra que mudou, pânico ao refazer: `invalid_op`) vira `OVERRIDE_RESOLVED` com `rejected` e `reason {code, message}`, a partida e o log ficam como estavam. Só a família `rewind` existe nesta fatia: `patch`, `unstick`, `pause` e `reveal_player` recebem `ERROR` ("not supported by this server yet") até a F7 e a F6.

**O relógio no rewind (defeito 2 do Python).** O relógio da F6 mora em `Live`, ao lado do `State`, e o rewind troca só `game`, `st` e `session`: o relógio **continua como está**, sem passar por nenhuma função que o recrie. O que a F6 acrescenta nesse caminho é a reconciliação (pausar na abertura da proposta e retomar na resolução, como o `reconcile_game_clock` do Python), num único ponto: `Live::apply_rewind`, com o comentário deixado ali.

**Histórico** (`GET /games/{id}/overrides/history`): lido do log pela tarefa da partida, com o rótulo de cada linha pelo mesmo filtro de carta virada da visão (a carta jogada por outro herói e ainda virada sai como "a card"; o espectador nunca vê o nome). `index` é a posição crua no log, `superseded` marca o que um rewind deixou de fora. Sem log (ou sem arquivo ainda), `{"total": 0, "decisions": []}`.

### 5.4 Relógio

A conta (débito, banco, prazo, suspensão por inatividade) é `clock.rs` no motor, pura, com o instante vindo de fora, e conferida contra o Python por fixtures próprias. O estado do relógio fica na partida do servidor, não no `State`. A tarefa da partida tem um só prazo no `select!`. Prazo vencido: escolha automática na ordem do Python (HOLD, SKIP, PASS, senão sorteio com o aleatório do sistema), gravada como `timer_timeout`, com os eventos de relógio na frente dos outros. Depois de reinício, o tempo parado não é cobrado.

### 5.5 Planejamento e pré-jogo

**Feito na F11.** Quatro mensagens, todas pela transação de `Live::mutate`, com o log no formato do Python e o refazer de `replay::apply`:

- **`UNCOMMIT_CARD`** (`Session::uncommit_card`, `phases::uncommit_card`): só em PLANNING; a carta volta ao fim da mão (desvirada, `played_this_round` falso) e o herói sai de `pending_inputs` sem mexer na ordem dos outros. Recusas, com o texto do Python: `has no committed card to take back`, `passed (empty hand); nothing to take back` (o herói que passou) e `Expected phase PLANNING, but game is in X`. Resposta `ACTION_COMPLETE` sem eventos; log `uncommit`.
- **`FINISH_PLANNING`** (`Session::finish_planning`): confere que o herói já confirmou (`must commit a card before finishing planning`) e responde `ACTION_COMPLETE`. O Python guarda o herói em `planning_done`, que só o herói de duas cartas (ultimate do Emmitt, não portada) lê; o estado do Rust não tem esse campo, e o herói de duas cartas cai no `not_ported!` de sempre. Log `finish_planning`.
- **`STARTING_POSITION`** (`Session::starting_position`, `starting_positions.rs`): `op` `move`, `request_swap`, `respond_swap` e `cancel`, só na R1T1 em PLANNING, com o herói sem carta confirmada. A regra é a do Python (`_legal_arrangement`: casa de nascimento do time, ou o transbordo no trono quando todas as casas estão ocupadas; trocar com companheiro). Aceita, a mudança tira as peças do tabuleiro e as põe de novo (isso muda a ordem em que o motor as enumera, como no Python) e refaz `last_turn_positions`. Resposta `STARTING_POSITION_UPDATED` ao autor e `STATE_UPDATE` a todos. **No log só entra a mudança aceita** (`{"type":"starting_position","r":1,"t":1,"hero":..., "sel":{"destination":{...}}}` ou `"sel":{"swap_with": <quem respondeu>}` com o `hero` de quem pediu); pedir, recusar e cancelar não são decisão.
- **Os pedidos de troca** moram na `Session` (`swaps`), não no `State`: são estado de tela do jogo ao vivo, o treino não os conhece e o `State` continua com 552 bytes. No máximo um por herói que pede (pedir de novo, mover, confirmar a carta ou ser trocado apaga os do herói), então a lista é limitada pelo número de heróis. Chegam à visão por `view::build_live(game, st, viewer, swaps)` (`starting_position.requests`, só os do herói que olha); `view::build` continua sem eles. O id do pedido é derivado da semente e de um contador **próprio** (o dos pedidos de resposta não anda com um pedido que o log não guarda), no formato do `uuid4().hex`.
- **`CHEATS_GOLD`** (`Session::cheats_gold`): `cheats_enabled` de `POST /games` vai para `Game::cheats_enabled` e para o cabeçalho do log (`cheats`). Sem a trapaça, `ERROR "Cheats are not enabled for this game"`. Resposta `ACTION_RESULT` com as seis chaves do Python (sem `awaiting_input`) e o evento `GOLD_GAINED` com `reason: "cheat"`; log `cheat_gold` (`hero` é quem **recebe**, `amount`). **As recusas do `CHEATS_GOLD` são devolvidas pelo tratador do Python, não levantadas**: por isso o autor recebe o `ERROR` e **todos** (ele inclusive) ainda recebem a `STATE_UPDATE`, sem eventos; `CommandError::is_returned()` marca esses casos e `Live::mutate` os trata à parte. Os erros levantados (vez errada, fase errada, `ValueError`) vão só ao autor, sem `client_action_id`, e não mandam nada aos outros.
- O refazer (`replay::apply`) aplica `uncommit`, `finish_planning`, `starting_position` e `cheat_gold` sem conferir a trapaça nem a fase do ouro (o registro é de confiança, como no Python). Um reinício devolve as posições, o ouro e a carta. **Os pedidos de troca pendentes também voltam (F8):** o Python os guarda no estado salvo; o Rust os grava no `meta.json` (`swaps`: o contador dos ids já emitidos e a lista de pendentes, com `serde(default)`: sem troca pedida a chave nem aparece e o arquivo é o de sempre) sempre que mudam, **antes** da linha do log da mesma jogada (a queda entre os dois apaga o pedido em vez de deixar uma troca já feita pedir de novo). Ao refazer a partida, `Session::restore_swaps` devolve só os pedidos que ainda valem (dois heróis da mesa, os dois sem carta confirmada em R1T1) e o contador inteiro, para um id velho que um cliente reenvie nunca casar com um pedido novo. O rewind os descarta (nos dois servidores) e grava a lista vazia. O mesmo vale para a partida que sai da memória pelo teto e volta. Custo: uma escrita pequena quando alguém pede, aceita ou cancela uma troca (só na R1T1); sem troca nada é montado nem gravado, e o treino não cria sessão.
- **Para a F6 (relógio):** o Python chama `stop_clock_for_accepted_decision(..., completes_planning=True)` no `CHEATS_GOLD` e trata `UNCOMMIT_CARD`/`FINISH_PLANNING` na corrida do prazo (`lost_deadline_race`); e o `UNCOMMIT_CARD` é recusado quando o relógio travou o planejamento (`planning_locked_by_timeout`). Nada disso existe no Rust até o relógio chegar (comentado em `Session::uncommit_card`).

## 6. Bots no jogo ao vivo enquanto o bot Rust não existe

Hoje só a `ludoroo-ai` tem bots ao vivo: `POST /games` com `bots: {herói: {kind: "random" | "heuristic" | "ismcts"}}`. O frontend `master` não manda esse campo. No Python o bot roda dentro do servidor, sobre uma cópia do estado do Python (`py:server/bots.py`).

Proposta em três passos:

1. **O encaixe (fatia F13).** Uma tarefa por partida com bots, com as mesmas regras do Python: recebe da tarefa da partida uma cópia do `State` quando a decisão é de um bot; calcula fora dela (`spawn_blocking`, com um teto de buscas simultâneas no processo); devolve um comando comum com o `request_id` que respondeu. Se a partida andou nesse meio tempo, o id não bate e o comando é descartado, pela mesma checagem dos humanos. Espera 0,5 s entre jogadas com humano na mesa, responde "pronto" sozinho, congela o desfazer e grava `"automatic": true` no log.
2. **`random` já, nativo.** É uma linha (sortear entre as opções oferecidas). Serve para uma pessoa testar a partida sozinha e para exercitar o servidor inteiro com partidas completas.
3. **`heuristic` e `ismcts` esperam o bot Rust** (`bot-no-rust.md`, plano em fatias). Até lá o servidor Rust responde 400 a esses tipos, e quem quer jogar contra o bot de hoje usa o servidor Python que já roda para o treino.

Alternativa que **não** recomendo: um processo Python ao lado, que acompanha a partida pelo log de decisões (o formato é o mesmo), refaz o estado no motor Python, roda o agente atual e responde pelo WebSocket. Funciona no PC, mas traz de volta a ponte que o ticket 13 fechou, cada processo de busca do Python ocupa 400 a 580 MB (não cabe no Pi) e qualquer diferença de regra entre os dois motores dessincroniza o bot. Fica como decisão 6.

**Informação oculta:** a tarefa entrega ao bot o `State` inteiro, como o Python faz. Olhar só o que o herói vê é contrato do bot (ele usa a visão por jogador), não do servidor.

## 7. Como conferir o servidor

Quatro camadas, da mais barata à mais cara:

1. **Biblioteca contra fixtures** (`cargo test`, sem servidor): visão e filtros (4.3), sessão e desfazer, aplicação do log, conta do relógio.
2. **A sonda de sessão** (`tools/servidor/`, trazida da pesquisa e rodada de novo a partir do repo):
   - `subir_python.py <porta> <dir>` sobe o servidor de referência com os padrões do uvicorn, escrevendo tudo em `<dir>`;
   - `gravar_sessao.py <porta> <saída.jsonl> [decisões]` faz o que um navegador faria: erros do REST, handshakes recusados (a resposta HTTP crua), uma partida Arien × Brogan com 2 jogadores e 1 espectador jogando sempre a primeira opção, os casos de borda e a troca de socket. Grava cada quadro enviado e recebido. Opções: `--rollback-a-cada N` (a cada N decisões, no primeiro pedido que oferece `can_rollback`, manda `ROLLBACK` e, na resposta seguinte, escolhe a **última** opção: é o uso real, desfazer para escolher outra coisa), `--varia` (uma opção que anda com o número da decisão, a mesma nos dois servidores, para a partida passar pelo upgrade, e um `ROLLBACK` que tem de ser recusado em cada pedido sem `can_rollback`), `--rewind-em N` (depois de N decisões, o cenário do rewind por votação: o histórico dos três pontos de vista, propostas recusadas na entrada, uma reprovada, uma cancelada, um cancelamento de quem não propôs e uma aprovada que volta 3 decisões) e `--silencio S` (a pausa abaixo);
   - `analisar_sessao.py <sessão.jsonl>` imprime ordem, chaves, tamanhos, pedidos, eventos e casos de borda.

   **A mesma sonda roda contra o servidor Rust** e as duas gravações têm de bater, quadro a quadro, por conexão. Para isso a partida do Rust precisa da mesma semente: o servidor aceita `GOA2_TEST_SEED` (variável de ambiente, só para teste, nunca no corpo do `POST /games`), com a semente lida da primeira linha de `<dir>/replays/<id>.jsonl`.

   **`comparar_sessoes.py <python.jsonl> <rust.jsonl> [--sem-visao] [--sem-desfazer] [--sondas <python.txt> <rust.txt>]`** (F1b) compara as duas gravações quadro a quadro, **por conexão**, e termina com código 1 se houver qualquer diferença fora da lista abaixo; no fim imprime a lista com quantas vezes cada item foi usado. Os ids sorteados são traduzidos pelo primeiro aparecimento (o padrão tem de bater). `--sem-visao` ignora o conteúdo de `view` e, nos eventos que chegam por `STATE_UPDATE` a quem não jogou, o que o filtro de visibilidade apagaria (`null` dentro de `metadata`, listas de carta compactadas, `token_type: "mine"`); o resto bate exato (tipos e ordem das mensagens, `ACTION_RESULT`, pedidos de quem decide, erros, os eventos de quem jogou). `--sem-desfazer` ignora `can_rollback` (serve a um servidor com o desfazer desligado, `GOA2_UNDO=0`); sem ela, `can_rollback` e a resposta ao `ROLLBACK` são comparados como o resto, e o comparador imprime quantos pedidos com `can_rollback` e quantos `ROLLBACK` conferiu. Um texto de erro que cita um id sorteado (o `request_id` velho cita o pedido em aberto) vale se o resto do texto bate e o id é o mesmo pelo primeiro aparecimento. `--sondas` compara também a saída de texto das duas sondas (erros do REST, listas, handshakes, 4002). A F1a chegou: rodar **sem** `--sem-visao` (a opção continua no script). Resultado de 07/12/2026, 300 decisões, 3 conexões, 1.520 quadros: 0 diferenças fora da lista; usadas `can_rollback` (364), `clock` (904) e `request_id` (224), mais os casos de link inválido e as listas. O comparador compara `view` inteira (não só o CRC) e os eventos filtrados exatos. A F4 chegou: os resultados com desfazer estão na seção 8.

   **Cuidado com a pausa da sonda.** `gravar_sessao.py` espera 0,15 s de silêncio depois de cada jogada antes da próxima. Com o Python lento (máquina com a geração do bot, carga ~20) a sessão parou sozinha em 91 de 300 decisões, e a do Rust fez as 300: as duas têm de fazer o mesmo número. Para a conferência da F1a foi usada uma cópia do script com 0,7 s; desde a F4 é a opção `--silencio 0.7` (as duas sondas têm de usar o mesmo valor).

   Receita (portas 8038 e 8028): subir o Python com `subir_python.py 8038 <dir>`; gravar com `gravar_sessao.py 8038 py.jsonl 60 > py.txt`; ler a semente da primeira linha de `<dir>/replays/<id>.jsonl`; subir o Rust com `GOA2_TEST_SEED=<semente> GOA2_PORT=8028 target/release/goa2-server`; gravar com `gravar_sessao.py 8028 rs.jsonl 60 > rs.txt`; comparar. O `.jsonl` do Python é o da partida da semente lida; o `.txt` do Python pode ser de outra partida, porque só o REST e os handshakes saem dele.
3. **Log cruzado.** Como o log de decisões tem o formato do Python, uma partida jogada no servidor Rust é refeita pela verificação de replay do Python (a que ele roda no fim de cada partida, `py:server/replay.py`), e uma partida do Python é refeita pelo `replay::rebuild`. Pega o que a sonda não exercita: `rollback`, `timer_timeout`, `ov_rewind`. **Feito na F5:** `tools/servidor/cruzar_log.py` refaz cada log no Python (as funções do servidor: `build_session_from_setup`, `_apply_decision`, `effective_decisions`, com `register_all_effects()` antes) e no Rust (`examples/refazer_log.rs`, que chama `replay::restore`) e compara o `digest` do estado e o pedido em aberto (sem `request_id`); com `--iguais A B` compara também os dois logs linha a linha, menos `ts`, `created_at`, `engine` e `game_id`. `tools/servidor/matar_e_continuar.py` mata o servidor de verdade (SIGKILL) no meio da partida e confere a volta.
4. **O frontend de verdade.** Um teste de fumaça com Playwright: frontend `master` com `BACKEND_ORIGIN` apontando para o servidor Rust, criar Arien × Brogan, duas abas, uma rodada inteira, nenhum erro no console.
5. **Replays e compartilhamento (F12).** `tools/servidor/jogar_ate_o_fim.py <porta> [--semente N] [--tipo QUICK|LONG] [--parar-em N]` joga uma partida inteira (escolhas sorteadas com semente) por WebSocket e imprime os tokens; `tools/servidor/comparar_replays.py --py <porta> --rs <porta> --replay <id> [--parcial <id>] [--vivas-py A --vivas-rs B] [--passo N] [--so-estado]` põe o **mesmo log** nos dois servidores (os dois com `GOA2_REPLAY_API=1`) e compara, depois de descomprimir (gzip e brotli) e de aplicar os patches até a posição, o conteúdo de `/replays`, `/replays/{id}`, `/replays/{id}/state` (decisão, rodada e turno, limites, 422, 404), o link (`POST /replays/{id}/share`, `/shared/{token}`, `/shared/{token}/state` em cada posição e nos dois `Accept-Encoding`, cabeçalhos, `/shares`, `DELETE`) e, com as partidas vivas de cada servidor, `POST /games/{id}/share` (jogador, espectador, outra partida, sem token, sem vencedor) e os relatórios de bug (validação, limite por partida, `GET`, `PATCH`, `DELETE`). `--so-estado` serve a logs sem vencedor com `rollback` e `ov_rewind` (os das sondas da 2). Cada servidor também lê o link assado pelo outro (o layout em disco é o do Python).

**O que pode ser diferente** (o comparador ignora ou traduz; todo o resto é igual):
- ids sorteados: `game_id`, tokens, `request_id`, `ping_id`, `proposal_id`. O comparador traduz pelo primeiro aparecimento, então o **padrão** tem de bater (depois do `ROLLBACK`, o id antigo reaparece);
- tempos: `clock`, `expires_at`, `ts`, `created_at`; e o campo `engine` do cabeçalho do log;
- a ordem entre conexões diferentes (a ordem dentro de cada conexão tem de bater);
- cabeçalhos HTTP `date` e `server`; o texto `msg` do 422;
- parâmetros e nível da compressão; a forma de um número não inteiro repassado (`POINTER`);
- de propósito: cliente lento é desconectado; os tetos da 2.4 (o Python não tem a maioria);
- **link inválido** (decisão 3): Python recusa o handshake com HTTP 403, Rust aceita e fecha com 4001, 4003 ou 4004 (o comparador confere o código certo para cada caso da sonda);
- **listas** de `GET /heroes`, `/heroes/metadata` e `/drafts/maps`: a do Rust é a do Python sem os heróis e mapas que o motor ainda não porta, na mesma ordem (o comparador confere isso);
- nada do desfazer: `can_rollback` e `ROLLBACK` são conferidos exatos desde a F4 (`--sem-desfazer` só para um servidor com o desfazer desligado); o conteúdo de `view` já é conferido (a F1a chegou);
- o Rust não oferece `permessage-deflate` até a F9, e não manda o cabeçalho `server`;
- **histórico** (F5): `GET /games/{id}/overrides/history` com o token de **outra** partida recebe 403 (o Python não confere se o token é desta partida e devolve o histórico); o cabeçalho do log tem o campo `engine` com o nome e a versão do servidor;
- **rewind** (F5): só a família `rewind`; `patch`, `unstick`, `pause` e `reveal_player` recebem `ERROR` "not supported by this server yet" até a F6 (`pause`) e a F7 (as outras).
- **pré-jogo e trapaça** (F11), todas fora do que o jogo de verdade manda: (a) o texto do `ValidationError` do Pydantic para um `destination` que não é um hex (`1 validation error for Hex ...`) é outro no Rust; o tipo (`ERROR`) e quem recebe batem; (b) `CHEATS_GOLD` com `amount` que não é número: o Python deixa o `TypeError` subir (a conexão cai), o Rust responde `ERROR "Amount must be a positive integer"`; com `amount` acima de 65535 (o ouro tem 16 bits) o Rust responde `ERROR "Amount is too large"` e o Python soma; com `amount` decimal o Rust recusa e o Python soma o decimal; (c) os pedidos de troca de posição ficam na sessão do servidor (o Python os guarda no `GameState`): um reinício do servidor os descarta (o Python os guarda no estado salvo; o rewind os descarta nos dois), porque o log só tem a troca aceita; e o `id` do pedido é derivado da semente e de um contador, não um uuid4 (o comparador o traduz como os outros ids).
- **replays, links e relatórios** (F12): (a) o texto `msg` de um corpo que não é JSON (`json_invalid`) vem da biblioteca (`Expecting property name...` no Python, `key must be a string...` no Rust); o `loc` e o tipo batem; (b) os **grupos** do link fecham no mesmo critério (compressão acima do dobro do keyframe, conferida a cada 8 patches, no máximo 512), mas o compressor é outro e os cortes saem em outras posições (o grupo de 128 a 144 posições do Python é de 104 a 120 no Rust, o mesmo tamanho em bytes); `X-Replay-Group-Start` e os bytes diferem, o conteúdo de cada posição não; o `meta.json` é compacto (o do Python tem espaços); cada servidor lê o do outro; (c) **tetos novos** que o Python não tem: pedido de relatório acima de 64 KiB recebe 413, o 5.001º relatório do servidor recebe 429 (`Bug report limit reached on this server (5000)`), e `GET /replays` lista no máximo 10.000 arquivos; (d) sem `GOA2_REPLAY_API` nem `GOA2_ADMIN_TOKEN` as rotas de administração nem existem (404 `Not Found`, como o Python); (e) o Rust não normaliza relatórios de bug gravados por versões antigas do Python (os que não têm `decision_index_version`), e não tem expurgo de replays por idade, então também não há o que "fixar" nos que têm link.
- **sala** (F8), todas fora do que o jogo de verdade manda (o comparador as confere pelo nome da conexão `sala-dif-*`: o que o Rust tem de responder está numa tabela, e o que o Python fez fica na contagem): (a) um texto que é JSON mas não é objeto (`[1,2]`, `null`, `5`, `"oi"`), de jogador ou de espectador: o Python deixa o `AttributeError` subir (a conexão cai com 1011), o Rust responde `ERROR "Message must be a JSON object"` e a conexão segue; (b) `NaN` e um texto aninhado fundo demais (60 mil `[`): o Python aceita `NaN` (fora do JSON) e estoura a recursão (1011), o Rust responde `ERROR "Invalid JSON"`; (c) quadro binário com um JSON válido: o Python derruba a conexão, o Rust o lê como texto; (d) `type` que não é texto (`5`, `null`, `true`, lista, objeto) tem a mesma resposta nos dois (`Unknown message type: 5`, `None`, `True`, `['a']`, `{'a': 1}`: o Rust escreve o `repr` do Python); (e) `Retry-After` do 429 é o que sobra da janela de uma hora, arredondado para o minuto na sonda de limite.

As gravações da pesquisa (423 quadros, 21 MB) ficaram em `/home/jonathan/.claude/jobs/fb16804f/tmp/servidor-rust/` e não vão para o repo: a sonda as refaz em um minuto.

## 8. Fatias

Para devs em Sonnet, uma sessão cada. "Pronto" é o teste que fecha a fatia. A bala traçante é a F1, em duas metades que andam em paralelo com a assinatura combinada antes (`view::build(game, st, viewer) -> Value`, `visibility::{events_for, request_for, awaiting}`).

| Fatia | O que entra | Pronto quando | Depende de |
|---|---|---|---|
| **F1a** Visão conferida (motor) | `trace_games.py --views`, `dump_view.py`, `view.rs`, `visibility.rs`, carta completa, `difficulty_stars`, 2 partidas 2v2 | CRC canônico igual em todas as partidas de herói pronto; teste de vazamento passa | — |
| **F1b** Servidor mínimo | workspace e `server/`; `GET /heroes/metadata`, `GET /drafts/maps`, `POST /games`, token de espectador; WebSocket com 403 e 4002; `GET_VIEW`, `COMMIT_CARD`, `PASS_TURN`, `SUBMIT_INPUT`; tarefa por partida com transação; `session.rs` mínimo (resultado, `request_id`); `comparar_sessoes.py`. Só memória, sem desfazer, sem relógio | sonda de 60 decisões igual à do Python; comando de teste que entra em pânico não derruba a partida nem as outras; **com a F1a junto: o frontend `master` joga Arien × Brogan até o fim** (Playwright) | — (a visão é um molde vazio até a F1a chegar) |
| **F3** Visão em pedaços | molde do tabuleiro, pedaços públicos, herói em duas versões, mensagem de espectador compartilhada | bytes iguais aos de antes; tempo e alocação por envio medidos antes e depois | F1 |
| **F4** Desfazer (feita, versão 6) | foto e âncora na sessão, `can_rollback`, `ROLLBACK`, congelar; a sonda ganha `--rollback-a-cada N` | sonda com desfazer igual à do Python | F1b |
| **F5** Log, reinício e rewind (feita, versão 7) | log no formato do Python, `meta.json`, refazer no acesso, sair da memória pelo teto, votação, `rewind`, histórico | log cruzado nos dois sentidos; matar o processo no meio da partida e continuar | F4 |
| **F6** Relógio | `clock.rs` com fixtures do Python, `SET_READY`, prazo, escolha automática, suspensão | fixtures iguais; sonda com tempo curto | F5 |
| **F7** Overrides | as 19 operações, `pause`, `reveal_player`, esquema exportado | cada operação contra uma fixture do Python | F5 |
| **F8** Sala | `PING`, `POINTER`, espectadores, entrada inválida, todos os tetos da 2.4, limite de criação por IP | casos de borda da sonda iguais; teste de cada teto | F1b |
| **F9** Compressão e memória | `yawc` × `soketto` medidos, nível, teste de memória com 8 partidas | handshake com a extensão; pico abaixo do teto | F3 |
| **F10** Draft | REST e WebSocket de leitura, modos, teto e validade | sonda de draft igual à do Python | F1b |
| **F11** Planejamento e pré-jogo (feita, versão 8) | `UNCOMMIT_CARD`, `FINISH_PLANNING`, `STARTING_POSITION`, `CHEATS_GOLD` | fixtures e sonda | F1b |
| **F12** Relatórios, compartilhamento, administração (feita, versão 9) | relatório de bug, `share`, `/shared`, `/replays`, rotas de ferramenta em uso | páginas `/replays` e `/reports` do frontend funcionam | F5 |
| **F13** Bots | o encaixe da seção 6 e o `random` | partida de bots `random` até o fim pelo servidor; 100 seguidas sem erro | F5 |
| **F14** Fecho | sonda de partida inteira (mais de 2.000 decisões), 8 partidas ao mesmo tempo, roteiro de Playwright completo | tudo igual; nenhuma diferença fora da lista da seção 7 | todas |

**F1b: feita (07/12/2026, versão 4).** A sonda de 60 decisões contra o servidor Rust bate com a gravação do Python com `--sem-visao --sem-desfazer`, sem nenhuma diferença fora da lista da seção 7 (323 quadros em 3 conexões); os testes de pânico estão em `server/tests/panic.rs`. **Falta da F1b:** o teste com o frontend `master` no Playwright, que só faz sentido com a F1a junto.

**F12: feita (08/12/2026, versão 9).** Resultados, todos no PC (cpus 4-7,12-15, `nice 19`; o motor `src/` não foi tocado, então a régua e o `--diag` não mudam e o treino não paga nada):
- **O que entrou** (`server/src/`): `shares.rs` (assar, ler e listar os links, o índice partida → link, o diff RFC 6902 próprio), `replays.rs` (ler o log, a lista, o estado de uma posição), `bugs.rs` (relatórios em arquivo), `rest_replay.rs` e `rest_bugs.rs` (as rotas), `Cmd::Position` em `live.rs` (rodada, turno, nº de decisões e herói de quem relata, pedidos à tarefa da partida) e `Registry::{heavy, blocking, bake_gate}`. O layout em disco é o do Python (`shares/<token>/g0000.json.br`, `meta.json`, `.by-game/`, relatórios `br_<8 hex>.json`): **cada servidor lê o link e o relatório do outro** (conferido nos dois sentidos).
- **Trabalho pesado fora das tarefas das partidas.** Refazer um log roda em `spawn_blocking` dentro de `catch_unwind`, com no máximo 2 ao mesmo tempo (`GOA2_REPLAY_JOBS`) e **um bake por vez** (`bake_gate`; quem espera acha o link pronto por `share_for_game`). Um pânico vira 500 `The bake process died; check server logs` e nenhuma partida cai. O bake refaz o log **uma vez** para a frente (`replay::build` + `apply` sobre `effective_indices`, os `ov_rewind` já resolvidos), guarda só duas posições (`Value`) e o grupo aberto (texto) na memória e descarta o resto; o 409 (partida sem vencedor) sai antes de gastar disco. `/replays/{id}/state` usa `replay::rewind` com `GameOptions { undo: true }` e `Viewer::All`: nenhuma mudança no motor.
- **Conferência contra o Python** (`tools/servidor/comparar_replays.py`, o mesmo log nos dois servidores com `GOA2_REPLAY_API=1`, conteúdo comparado depois de descomprimir gzip e brotli e aplicar os patches): (a) partida rápida Arien × Brogan de 735 decisões, **todas as posições** (`--passo 1`): 2.249 conferências iguais (o estado do visualizador, e o compartilhado em brotli e em gzip em cada posição, os cabeçalhos e a lista de links); (b) a de 1.648 decisões, Rowenna × Brogan longa (`--passo 9`): 594 iguais; (c) o log da sonda `--rollback-a-cada 6 --rewind-em 150` (342 decisões, com `rollback` e 1 `ov_rewind`, sem vencedor), todas as posições, `--so-estado`: 359 iguais; (d) as rotas com partidas vivas de cada servidor (`POST /games/{id}/share` de jogador, de espectador, de outra partida, sem token e sem vencedor; relatórios de bug com validação, limite de 10 por partida, `GET`, `PATCH`, `DELETE`): 385 iguais e **1 diferença**, o texto do erro de JSON (item de propósito (a) da seção 7). A semente de 128 bits do cabeçalho passa inteira (o `serde_json::Value` não a guarda: `RawValue`). Os dois servidores leem o link do outro com o mesmo conteúdo.
- **As sondas de antes seguem iguais** (300 decisões, 3 conexões, `--silencio 0.7`, Python e Rust com a mesma semente, 3 sondas ao mesmo tempo): a normal (1.520 quadros, 365 pedidos com `can_rollback`, 0 diferenças, logs de 301 linhas iguais), `--rollback-a-cada 6 --rewind-em 150` (1.771 quadros, 42 `ROLLBACK`, 428 pedidos, 6 históricos, 343 linhas) e `--varia --rollback-a-cada 3 --rewind-em 100` (1.973 quadros, 86 `ROLLBACK`, 527 pedidos, 6 históricos, 381 linhas); `cruzar_log.py` deu IGUAL nos dois sentidos nas três.
- **Frontend `master` (Playwright, capturas em `/home/jonathan/.claude/jobs/fb16804f/tmp/f12/`):** a partida de 970 decisões chega ao fim, o botão "Share replay" mostra "Copy replay link" (POST 201); `/shared/<token>` abre na decisão 0, vai ao fim (decisão 970 de 970, `WINNER: RED`, 9 grupos aplicados, 0 erros no console); `/replays` lista 4 partidas com `SHARED`, `copy link` e `revoke`; `/replay/<id>?decision=300` mostra o replay de administrador com as mãos reveladas; "Report bug" envia (POST 201) e `/reports` lista o relatório com `R34 · T4 · #970`, e "Resolve" faz o `PATCH` (200) e a linha vira `RESOLVED`. Receita na `construcao.md`.
- **Custo de servir um replay** (release do repo, fat LTO; partida longa de 1.648 decisões, Rowenna × Brogan; a mesma máquina que o Python): **assar o link 2,4 s e pico de 36 MB** (processo parado: 7 MB; o mesmo log leva **22,6 s** no Python, 9,4 vezes); a partida de 970 decisões, 1,5 s; ~1,5 ms por decisão, linear. O link (14 grupos, 356 KB em disco) se serve em **0,8 ms** o grupo (brotli, direto do disco) ou 4,4 ms (gzip montado na hora); `GET /shared/{token}` (157 KB) 0,9 ms; `/replays/{id}/state` 10 ms na decisão 500 e 61 ms no fim (refaz do começo, sem cache); `GET /replays/{id}` 4,6 ms; `GET /replays` 0,5 ms. **Pico de memória** (`VmHWM`) do processo: o do bake, 36 MB; servir o link e o visualizador não o aumenta. No Raspberry (3 a 4 vezes mais lento) um bake de 1.648 decisões leva ~8 s; no teto de 50 mil registros (~75 s aqui) o log inteiro vai à memória como `Value` (algumas dezenas de MB), tudo abaixo de 100 MB. A janela do brotli é de 1 MiB (o Python usa 4 MiB): mesmo tamanho em bytes, 6 MB a menos no pico (42 para 36 MB).
- **Tetos** (todos configuráveis, na tabela da 2.4): 2 replays pesados ao mesmo tempo e 1 bake por vez; 10 relatórios por partida, 5.000 no servidor e 64 KiB por pedido; título de 120 e descrição de 4.000 caracteres; 10.000 arquivos na lista de replays.
- **Deixado de fora:** expurgo de replays por idade (e o "fixar" os que têm link; o Rust ainda não apaga nenhum replay); a normalização de relatórios gravados por versões antigas do Python (sem `decision_index_version`); cache das posições do visualizador (cada `/replays/{id}/state` refaz do começo, 10 a 60 ms numa partida de 1.648 decisões; o Python guarda um cursor por partida); as rotas REST de jogada (`GET /games/{id}`) que o frontend `master` não chama; teste automático de `Config::from_env` (as variáveis novas só passam pelo teste de integração com `Config` montada à mão).

**F11: feita (08/12/2026, versão 8).** Resultados, todos no PC (cpus 4-7,12-15, `nice 19`):
- **Fixtures gravadas do Python** (`tools/servidor/gravar_prejogo.py`, `tests/fixtures/prejogo/`, teste `server/tests/pregame.rs`): três partidas, 196 mensagens (74 em Arien e Rowenna × Brogan e Misa com trapaças, 9 sem trapaças, 113 num passeio sorteado de 3 × 3 em `vexing_cliffs`, onde cada time tem 2 casas de nascimento para 3 heróis, o caso do transbordo no trono), 92 delas recusadas, 60 registros no log. Em **cada** mensagem batem: a resposta ao autor (campo a campo), a `STATE_UPDATE` de cada herói e do espectador (CRC-32 cru e canônico), o `digest` do estado e os registros do log. Cobrem mover (certo, repetido, fora do mapa, hex que não fecha, transbordo no trono), pedir/recusar/cancelar/aceitar a troca, o pedido que some quando o herói confirma, `CHEATS_GOLD` certo e recusado (com e sem `cheats_enabled`), desconfirmar, terminar, e o segundo turno (as posições já não mudam). O teste falha de verdade (um CRC adulterado de uma fixture derruba a partida na mensagem certa).
- **Sonda contra o Python com `--prejogo`** (Arien e Rowenna × Brogan e Misa, trapaças ligadas, 5 conexões, `--silencio 0.7`): 120 decisões, 1.099 quadros, **0 diferenças fora da lista da seção 7** (usada só a do texto do Pydantic, 2 vezes; 98 ids sorteados traduzidos, incluindo os pedidos de troca); os dois logs de 137 linhas são **iguais linha a linha** e cada um se refaz no Python e no Rust com o mesmo estado e o mesmo pedido em aberto. Outra execução com `--prejogo --varia --rollback-a-cada 4 --rewind-em 100` (200 decisões, 2.022 quadros, 51 `ROLLBACK`, 6 históricos iguais, rewind aprovado por 3 de 4 votos): 0 diferenças, logs de 256 linhas iguais, 1 `ov_rewind`.
- **As sondas de antes seguem iguais** (300 decisões, 3 conexões, `--silencio 0.7`, 0 diferenças e logs iguais linha a linha): a normal (1.520 quadros, 365 pedidos com `can_rollback`, 301 linhas), `--rollback-a-cada 6 --rewind-em 150` (1.771 quadros, 42 `ROLLBACK`, 428 pedidos, 6 históricos, 343 linhas) e `--varia --rollback-a-cada 3 --rewind-em 100` (1.965 quadros, 85 `ROLLBACK`, 533 pedidos, 6 históricos, 380 linhas). O cruzamento de logs (`cruzar_log.py`) deu IGUAL nos quatro sentidos nas quatro sessões.
- **Restart e rewind** (`server/tests/persist.rs`, `the_pregame_moves_are_logged_and_a_restart_and_a_rewind_redo_them`): mover, pedir e aceitar a troca, trapaça, confirmar, desconfirmar, confirmar e terminar vão para o log na ordem e no formato do Python; um reinício devolve a mesma visão; o rewind para depois da troca devolve a visão daquele ponto e o pré-jogo volta a valer; um segundo reinício, com o `ov_rewind` no log, refaz a mesma partida. `server/tests/http.rs` confere `cheats_enabled` pelo REST (a visão, o `ACTION_RESULT` sem `awaiting_input`, e a recusa devolvida que ainda manda a `STATE_UPDATE`).
- **Motor tocado** só em `phases.rs` (duas funções novas), `starting_positions.rs`, `session.rs`, `replay.rs`, `view.rs` (`build_live`) e `state.rs` (`Game::cheats_enabled`); nada do `src/effects/` e nada no caminho de `submit_input`. Régua em passada mediana, antes (`c0cc44e`) 674 / 721 / 730 mil decisões/s, depois 697 / 708 / 711 (alternados, 3 rodadas de 10 s, cpu 5): iguais no ruído. `--diag`: cobertura, blocos, bytes de heap e `State` (552 bytes) idênticos; os tempos por decisão do `--diag` ficaram 2 a 5% acima (1.320 × 1.350 a 1.395 ns), inclusive em "copiar o estado" (207 × 218 ns), onde não há código novo: é o layout do binário (como o comentário do `Cargo.toml` já avisa), e a régua oficial não o confirma.
- **De propósito, fora do que a sonda exercita:** as diferenças da seção 7 (texto do Pydantic para um destino que não é hex; `amount` que não é número ou passa de 65535; pedidos de troca perdidos num reinício) e o relógio, que fica para a F6 (ver 5.5). O herói de duas cartas (Emmitt) cai no `not_ported!` de `finish_planning`, como no resto do motor.

**F5: feita (08/12/2026, versão 7).** Resultados, todos no PC (cpus 4-7,12-15, `nice 19`):
- **Sonda contra o Python, 300 decisões, 3 conexões, `--silencio 2`, 0 diferenças fora da lista da seção 7**, em três execuções: (a) a sonda normal, 1.520 quadros e 364 pedidos com `can_rollback`; (b) `--rollback-a-cada 6 --rewind-em 150`, 1.771 quadros, 42 `ROLLBACK`, 428 pedidos, 6 históricos iguais (rótulos, índices, `superseded`) e o rewind aprovado que volta 3 decisões; (c) `--varia --rollback-a-cada 3 --rewind-em 100`, 1.973 quadros, 86 `ROLLBACK`, 527 pedidos, 6 históricos. **Cuidado com a pausa:** com 3 sondas do Python ao mesmo tempo e `--silencio 0,7`, a sonda do Python parou sozinha em 202, 229 e 276 decisões (o servidor lento não respondeu antes da próxima jogada) e os 300 do Rust ficaram sem par; as três acima rodaram com 2 s e as duas partes fizeram as 300.
- **Log cruzado nos quatro sentidos** (`cruzar_log.py`): os logs gravados pelo Python (as três sessões acima) se refazem no Python e no Rust com o mesmo estado e o mesmo pedido em aberto; os gravados pelo Rust (as mesmas três e uma de 4.000 decisões com `--varia`) idem; e os logs das duas partes, da mesma sonda com a mesma semente, são **linha a linha iguais** (301, 343 e 381 linhas) menos `ts`, `created_at`, `engine` e `game_id`. O primeiro cruzamento deu uma diferença, e a causa era do script, não do motor: sem `register_all_effects()` o Python refazia a partida sem nenhum efeito de carta (ver "Armadilhas" em `construcao.md`).
- **Matar no meio** (`matar_e_continuar.py`, o binário de verdade): SIGKILL com um pedido aberto, os mesmos tokens, a mesma visão de cada jogador, o mesmo `request_id`, uma resposta ao pedido antigo vale e o log ganha a linha; rewind aprovado e SIGKILL de novo devolve o estado do rewind; `GOA2_MAX_GAMES=1` tira a parada da memória e a traz de volta igual, e com todas conectadas a criação recebe 503; `GOA2_REPLAY=0` não cria arquivo. Testes de biblioteca e de servidor: `tests/replay.rs` (7), `server/tests/persist.rs` (9: reinício, linha cortada, log cheio, teto, log que não se refaz, rewind aprovado, reprovado, cancelado e expirado, histórico filtrado, sem log) e `server/tests/http.rs` (histórico e token).
- **Motor tocado** só em `session.rs` (`epoch` no `request_id` e `advance` do log) e no `replay.rs` novo: régua em passada mediana, antes (`cefa688`) 307,0 / 304,0 / 307,0 mil decisões/s, depois 301,0 / 305,3 / 306,1 (iguais no ruído, medidos alternados, 3 rodadas de 10 s, cpu 5); `--diag` igual (`State` 648 bytes, 4.365 de heap em 34 blocos, 34 alocações e 6.417 bytes por decisão).
- **Deixado pronto:** o **relógio da F6** entra em `Live` ao lado de `game`/`st`/`session`; `Live::apply_rewind` troca só esses três, então o relógio nunca passa por uma função que o recrie (defeito 2 do Python); a F6 acrescenta ali a pausa na proposta e a retomada na resolução, e o `select!` da tarefa já tem o prazo da proposta. O **link de compartilhamento da F12** usa `replay::restore`/`rewind` e `history::build` sobre o arquivo do log, sem tocar na partida viva. As famílias `patch`, `unstick`, `pause` e `reveal_player` são da F6 e da F7.

**F4: feita (08/12/2026, versão 6).** A sonda com desfazer contra o servidor Rust bate com a gravação do Python **sem `--sem-desfazer`**, 300 decisões, 3 conexões, **0 diferenças fora da lista da seção 7**, em cinco execuções (PC, cpus 4-7,12-15, `--silencio 0.7`): (a) a sonda normal, só com o `ROLLBACK` da borda (o antigo teste): 1.520 quadros, 364 pedidos com `can_rollback` conferidos; (b) `--rollback-a-cada 6`: 40 desfazeres e 1 recusado, 1.723 quadros, 424 pedidos; (c) `--rollback-a-cada 2`: 148 `ROLLBACK`, 2.258 quadros, 883 pedidos; (d) `--varia --rollback-a-cada 3`, que passa pela fase de upgrade e tenta 7 `ROLLBACK` que têm de ser recusados: 86 `ROLLBACK` (79 desfeitos), 1.927 quadros, 529 pedidos; (e) a mesma com 900 decisões e `--rollback-a-cada 4`: 208 `ROLLBACK` (196 desfeitos, 12 recusados), 5.522 quadros, 1.551 pedidos, mais os de upgrade (sem `can_rollback`). O que a sonda não alcança em 300 decisões: pedido a outro jogador no meio de um turno e mina ou palpite revelado (fronteiras da âncora); esses caminhos ficam nos testes de `tests/rollback.rs` e no log cruzado da F5. Motor tocado só em `Request::can_rollback`, `process_stack_anchored` e `rollback_owner`: régua e `--diag` iguais (`docs/construcao.md`).

**F1a: feita (07/12/2026, versão 5).** Ver a seção 4.5. As quatro funções abaixo, que a F1b deixou provisórias, agora fazem o que o Python faz; o que segue é o que a F1b entregou e a F1a encontrou:

**As quatro funções que o servidor chama.** O servidor só chama quatro funções do motor, todas com `Viewer` (`Hero(índice em Game::heroes)`, `Spectator`, `All`):
- `view::build(&Game, &State, Viewer) -> Value`: a visão inteira do Python (`views.py`). **A sonda lê `view["phase"]` e, em `view["teams"][*]["heroes"][*]`, `id`, `hand[0]["id"]` e `current_turn_card`**.
- `visibility::events_for(&Game, &State, &[Value], Viewer) -> Vec<Value>`: o filtro da 4.2; recebe `wire::event_json` de cada evento. Quem chama manda a lista inteira, mesmo para o autor; "`events` some quando a lista é vazia" é decidido no servidor, **antes** do filtro (como no Python).
- `visibility::request_for(&Game, &State, &Value, Viewer) -> Option<Value>` e `visibility::awaiting(&Game, &State) -> Vec<String>`: são os do Python (só quem pode responder recebe o pedido; `simultaneous` corta `players` para a entrada do próprio jogador), conferidos por CRC na F1a.
- O servidor monta `STATE_UPDATE` e `ACTION_RESULT` em `server/src/live.rs` (`state_update`, `action_result`); `view::build` é chamada uma vez por conexão e por envio, e a mensagem do espectador é montada uma vez e compartilhada (`Arc<str>`). A F3 troca isso por pedaços prontos (4.5).

Em paralelo, com 2 devs: (F1a ‖ F1b) → (F4 ‖ F10) → (F5 ‖ F11) → (F6 ‖ F8) → (F7 ‖ F3) → (F9 ‖ F13) → F12 → F14. Para o grupo jogar no dia a dia sem relógio nem draft bastam F1, F4, F5, F8 e F11. A F7 é a maior (820 linhas no Python): se não couber, corta em `patch` (15 operações) e `unstick` (4).

Toda fatia segue o `CLAUDE.md`: `cargo fmt`, `cargo clippy -D warnings`, nenhum `unwrap` em dado de fora, compilação e testes em `taskset -c 4-7,12-15 nice -n 19`. A primeira compilação da F1b baixa tokio e axum: é o único download do plano até a F9.

## 9. Decisões para o Jonathan

### Respostas (07/12/2026)

Onde uma resposta contradiz o resto do documento, vale a resposta.

- **Download:** autorizado baixar `tokio`, `axum` e dependências do crates.io. Condição: nada disso pode pesar no bot de treino. O pacote do motor não depende do servidor (workspace, seção 2.1) e a compilação segue nas cpus 4-7,12-15.
- **1. Guardar a partida:** só a lista de lances, desde que o rewind funcione e, no fim, exista o link para compartilhar o replay (fatias F5 e F12 passam a ser obrigatórias, não opcionais).
- **2. Comprimir as mensagens do WebSocket:** sim, pelas melhores práticas, dentro do Rust com biblioteca pronta (um proxy na frente não comprime WebSocket; ver abaixo). **O frontend não muda:** ele abre o canal com `new WebSocket(url)` (`fe:src/api/socket.ts:40`) e o próprio navegador combina a compressão com o servidor.
- **3. Link inválido:** o Rust manda o código certo (4001, 4003, 4004), para o frontend mostrar "link inválido" e parar. Diferença de propósito em relação ao Python; o defeito está anotado em `docs/defeitos-do-python.md` para o Jonathan corrigir no Python.
- **4. Relógio depois do rewind:** tem de funcionar. O Rust mantém o relógio. Diferença de propósito; o defeito está anotado em `docs/defeitos-do-python.md` para o Jonathan corrigir no Python.
- **5. Tetos:** sem limite, ou configurável. Os tetos de produto (partidas na memória, espectadores, registros de log, rascunhos de draft) nascem **desligados** e viram configuração; o Pi liga os dele no arquivo de configuração. Os que protegem a memória contra cliente defeituoso (tamanho do quadro, filas, mensagens por segundo) ficam ligados com folga e também são configuração.
- **6. Bots antes do bot Rust:** opção A. O servidor Rust só tem o bot aleatório; o bot de verdade segue no servidor Python. O objetivo é o Rust substituir o Python também nisso, mas fica para o final: a fatia F13 com os bots de verdade entra depois do bot Rust (`bot-no-rust.md`).
- **7. O que nasce ligado:** tudo o que o Python já tem, inclusive o log de texto.
- **8. Qual frontend:** o `master` agora. As diferenças da `ludoroo-ai` (criar partida com bots, contrato 10) entram no final, junto com os bots de verdade (item 6).

**Compressão: onde fazer.** Um proxy na frente (nginx, Caddy, Cloudflare) comprime respostas HTTP, mas a compressão de WebSocket (`permessage-deflate`) é combinada entre o navegador e quem fala o WebSocket: o proxy só repassa. No Python quem comprime é a biblioteca de WebSocket do uvicorn, não o nginx. O equivalente no Rust é uma biblioteca pronta que comprima (`yawc` ou `soketto`, seção 1), não código nosso. **Não confirmado:** se a compressão sobrevive ao caminho de produção (navegador, Worker da Cloudflare, túnel, servidor). Se a Cloudflare a derruba, ela não acontece hoje nem com o Python; a F9 mede isso antes de escolher a biblioteca.

### As perguntas, como foram feitas

1. **Como guardar a partida.** *Recomendo: só a lista de lances.* É como a notação de uma partida de xadrez: ocupa quase nada e o Rust refaz a partida em milésimos de segundo. O Python guarda uma foto de 210 KB a cada lance. O risco: se uma regra for corrigida com partidas em andamento, a notação antiga pode não refazer igual. Alternativa: guardar também uma foto por rodada (mais código e mais disco, sobrevive à troca de versão). Sugiro decidir a troca de versão no ticket 09, por exemplo "partida em andamento termina na versão em que começou".
2. **Comprimir as mensagens.** *Recomendo: sim.* Cada atualização tem 90 KB e cai para 10 KB comprimida, como o Python já faz. Pela internet de casa do Pi é a diferença entre fluido e travado. O custo é usar uma biblioteca menos conhecida, escolhida por medição na F9. Alternativa: sem compressão, aceitável só em rede local.
3. **Link de partida inválido.** *Recomendo: igual ao Python.* Hoje, pelo código do frontend, o navegador fica tentando reconectar sem parar, porque o Python recusa a conexão antes de dizer o motivo (medi a recusa; não testei num navegador). O frontend foi escrito para mostrar "link inválido" e parar, mas o Python nunca manda o código que ele espera. Alternativa: o Rust mandar o código certo; fica melhor para quem joga, e deixa de ser idêntico. Vale relatar o defeito ao Python original.
4. **Relógio depois de voltar a partida por voto.** No Python, uma partida com tempo fica **sem relógio** depois do rewind; parece defeito. *Recomendo: copiar o Python agora e relatar ao Python original.* Alternativa: manter o relógio.
5. **Limites novos** (tabela da 2.4): 32 partidas na memória no Pi, 16 espectadores por partida, mensagem de até 64 KiB, cliente muito lento é desconectado e reconecta. O Python não tem nenhum deles; sem eles não há como garantir o teto de 200 MB. *Recomendo os valores da tabela*; todos mudam por configuração.
6. **Bots antes do bot Rust.** *Recomendo: só o bot aleatório no servidor Rust*, e o bot de verdade continua no servidor Python até o bot Rust chegar. Alternativa: um processo Python ao lado do servidor Rust (seção 6): funciona no PC, não cabe no Pi.
7. **O que nasce ligado numa partida criada pelo frontend.** *Recomendo:* desfazer, log de decisões (e com ele rewind e volta depois de reinício) ligados; log de texto desligado (o Python grava um `.log` e um `.json` que nada lê); relógio conforme o formulário.
8. **Frontend da `ludoroo-ai`** (o da porta 3018, que cria partidas com bots). A restrição escrita é o `master`. *Recomendo: só o `master` agora*; as diferenças são poucas (contrato 10) e entram com a F13.

A resposta fora das opções (ticket 10) não é decidida aqui: o servidor repete o que o motor fizer.

## 10. Não confirmado

- **Medido na F1b (PC, cpus 4-7,12-15 com `nice 19`):** compilação limpa do servidor em release (71 pacotes, 53 baixados; só o primeiro `cargo build` baixa) em **24 s** de relógio (1 min 10 s de cpu somando os núcleos); o binário `goa2-server` tem **23,9 MB** com `debug = 1` (linhas de depuração) e **3,6 MB** depois de `strip`; o processo, depois da sonda de 60 decisões com 3 conexões, fica em **7,6 MB** de memória residente (pico igual). A compilação cruzada para o Pi **não foi feita**.
- Memória do servidor e custo da compressão **no Pi** (as contas da 2.4 e da 4.1 são do PC ou estimativa).
- Se `yawc` e `soketto` encaixam no upgrade do axum 0.8 sem código de cola grande (o `yawc` anuncia a feature `axum`; o `soketto` não).
- ~~Se a ordem das casas que o Rust guarda (`Board::py_order`) é a do dicionário `board.tiles` do Python.~~ Respondido pela F1a (CRC cru): dentro das zonas sim; as casas fora delas (buracos e margem) vêm de um `set` e saem na ordem de `py::union_order` (4.5).
- ~~Se o `serde_json` lê e escreve a semente de 128 bits como número num campo `u128` sem a feature `arbitrary_precision`.~~ Respondido pela F5: sim, num campo `u128` de uma `struct` (por tipo). O `Value` não carrega, então o cabeçalho nunca passa por `Value`.
- Se o escape de caracteres de controle é idêntico entre `json.dumps` e `serde_json`. O CRC cru pega.
- Se o Python dá `request_id` novo ao pedido pendente depois de um reinício (não medido). No Rust o id aberto volta igual depois de um reinício e é novo depois de um rewind (visto no rewind do Python).
- O nível de compressão que o uvicorn usa.
- A referência andou para `f6e69c6` durante a pesquisa; `src/goa2` não mudou desde `dc95744` (`git diff --stat` vazio).
