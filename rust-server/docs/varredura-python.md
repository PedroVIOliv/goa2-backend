# Varredura do Python (F15)

> Versão 3 · 08/12/2026 · lote de consertos B (`consertos-b`): "Falta portar" 2, 4, 6, 7 e 8 resolvidos (CORS, as dez rotas REST de jogada e o relógio delas, a autoverificação do log, os relatórios de bug antigos, `GOA2_LOG_LEVEL`; `/docs`, `/redoc` e `/openapi.json` ficam de fora de propósito) e os itens 9 a 12 de "Regra não conferida" conferidos contra o Python (reinício, relógio, refazer o log, `PING`). Uma divergência achada e corrigida: a visão do replay de uma partida com relógio perdia o `time_control`; outra no `Session::advance_none` (o pedido aberto perdia o `request_id`).
>
> Versão 2 · 08/12/2026 · lote de consertos A (`consertos-a`): os itens 1 a 3 e 5 a 8 de "Regra não conferida" ganharam partida gravada no Python e conferida decisão a decisão (cinco fixtures `situacoes-*`, mais a `efeitos-completos` do servidor), sem divergência de regra; o item 4 não foi alcançado; "Falta portar" 3 e 9 resolvidos (o `add_effect` com o `ActiveEffect` inteiro, o `BASIC_ACTION_STAT_BONUS` e o `UPGRADE_PHASE` sem opções). Versão 1: inventário do `src/goa2/` contra o Rust (tipos, efeitos, API, símbolos, versões de regra), cobertura de linha de regra pelas fixtures, pela caça e pelas sondas do servidor, e os três itens pendentes conferidos.

Levantamento do que o Python de referência (`ludoroo-ai`, `src/goa2/`) faz e o Rust ainda não, e do que o Rust faz sem nunca ter sido comparado com o Python. O método e os scripts estão abaixo; o veredito de cada linha das tabelas está em `tools/varredura/julgamentos.py`. A versão 1 não alterou nada em `src/`, `server/src/`, `tests/` nem nas fixtures; a versão 2 mexeu no motor (`src/engine/`, `src/effects/`), em `tests/` e nas fixtures (itens riscados abaixo).

## Resumo

| O quê | Número |
|---|---|
| Valores de `Enum` de regra (33 tipos) | 435, **410 com par no Rust**; os 25 sem par são 9 do `InputRequestType`, 9 do `StepType`, 3 do `ResolutionStep` e 4 do `CardKnowledgeStatus`: nenhum é alcançável no jogo (morto, só da IA, só da Cordelia ou legado) |
| Efeitos de carta (`effect_id`) | 618; **597 com texto no gancho do Rust**; os 21 sem são 18 da Cordelia (beta) e 3 do herói de teste `rogue` |
| Rotas REST | 42 no Python: **42 têm dono no Rust** (as 10 rotas REST de jogada entraram no `consertos-b`: `GET /games/{id}`, `ready`, `cards`, `uncommit`, `pass`, `planning-done`, `input`, `advance`, `rollback`, `cheats/gold`, em `server/src/rest_game.rs`; `/docs`, `/redoc` e `/openapi.json` do FastAPI não contam e ficam de fora de propósito). As 2 rotas de WebSocket, todos os tipos de mensagem e todos os campos de pedido têm dono; o Rust não tem rota que o Python não tenha |
| Símbolos de `src/goa2/` (módulos, classes, funções, métodos) | 1.854: **1.652 (a) portados**, **(b) faltavam portar 12 (as 10 rotas REST de jogada, o relógio delas e o `_result_to_response`), todos portados no `consertos-b`**, **167 (c) fora de propósito** (beta, IA, ferramenta, legado, formato de save do Python), **23 (d) mortos no Python** |
| `not_ported!` no Rust | 31 pontos (33 na versão 1: os 2 alcançáveis por caminho raro, item 9 de "Falta portar", saíram na versão 2). Os 7 de `src/effects/mod.rs` com "efeito {id}: ..." são o ramo "efeito sem braço" (a regra do projeto é que nenhum herói pronto chegue lá; esta varredura não conferiu isso); os outros 24 são entrada que o motor não monta (ator "system", quem não é herói, ficha fora do tabuleiro) |
| Versões de regra | o Python mantém 12 (28 pontos de leitura); o Rust só joga a 12 (um log de versão menor dá `ReplayError::Rules`) |
| Linhas de regra (`engine/`, `domain/`, `scripts/` dos heróis, `server/`, `draft/`) | 23.109; **20.105 executadas (87,0%)** por 119 execuções de fixtures, 1.200 partidas da caça (6 mapas) e as sondas do servidor |
| Linhas não executadas (3.004) | **classe 1, regra alcançável nunca exercitada: 1.135** (engine 431, domain 78, heróis 28, draft 1, servidor 597: reinício e limpeza 203, REST de jogada 127, outros 267); **classe 2, beta: 54**; **classe 3, defesa ou morto: 1.549** (933 em funções inteiras mortas ou legadas e 616 em linhas de guarda dentro de funções vivas: `raise`, retorno vazio, log); **classe 4, só ferramenta ou IA: 266** |
| Linhas dos heróis (`scripts/`, 4.571) | **4.439 executadas (97,1%)**; as 132 sem execução são 28 de classe 1 (em 16 funções, lista no item 5 de "Regra não conferida"), 20 da Cordelia, 60 em código morto ou legado, 17 de guarda e 7 só de IA |

Na versão 3 (`consertos-b`), as linhas de classe 1 das rotas REST de jogada, do reinício e da limpeza, do relógio, de refazer o log e de `PING` (itens 9 a 12 de "Regra não conferida") passaram a ser exercidas por sondas contra o Python (`gravar_rest.py`, `reiniciar.py`, `gravar_sessao.py --passa`, `comparar_replays.py`); a cobertura de linha não foi medida de novo, e os totais acima continuam os da versão 1.

Na versão 2, 46 linhas de classe 1 (itens 1 a 3, 6 a 8 e a topologia do item 7 de "Regra não conferida") passaram a ser executadas por partida gravada no Python e refeita no Rust; os totais acima continuam os da versão 1.

A caça (600 execuções, duas sementes cada, `--seed-base 900`, 200 partidas por mapa) acabou sem uma falha. O achado mais importante é o item 1 de "Falta portar": o frontend `master` responde as perguntas de número com o id como **texto**, e o Rust só aceita o **número** (a prova está em "Itens pendentes conferidos").

## Falta portar

Em ordem do que um grupo encontra primeiro numa partida normal. Tamanho: pequeno (menos de um dia), médio (alguns dias), grande (uma fatia inteira).

| # | O que falta | Tamanho | No Python |
|---|---|---|---|
| 1 | ~~**Resposta de número como texto**~~ **(resolvido na junção da varredura: `selection_from_json` lê o texto como o Python, `int()` no `SELECT_NUMBER` e texto exato no caminho de minas; teste `numbers_answered_as_text_replay_the_same`)** (`Sel::Int`). O frontend manda `"2"` e o Rust recusa (`InvalidSelection`); quebra toda carta que pergunta um número (Dodger, Cutter, Ignatia, Emmitt, Trinkets, Mortimer, Hanu, Rowenna, Mrak), o caminho de minas da Min e o espelho da Razzle. Detalhe e prova em "Itens pendentes conferidos", (i) | pequeno | `engine/steps/selection.py:372`, `engine/steps/movement.py:696`, `engine/steps/pieces.py:283` |
| 2 | ~~**CORS opcional** (`GOA2_CORS_ORIGINS`, `GOA2_CORS_ORIGIN_REGEX`)~~ **(resolvido no `consertos-b`: `server/src/cors.rs`, uma camada do axum sem biblioteca nova (nem `tower-http` nem `regex`): origens por lista ou `*`, a expressão regular do Python (`fullmatch`) num subconjunto (literais, `.`, `[...]`, `\d \w \s`, grupos, `|`, `* + ? {m,n}`) que roda em tempo linear e recusa ao subir o que não lê, `Vary: Origin`, preflight com `Access-Control-Allow-Methods`, `-Headers` e `Max-Age` como o Starlette. Conferido por `tools/servidor/sonda_cors.py` (o mesmo roteiro nos dois servidores, 271 linhas iguais: origem da lista, da expressão e de fora, preflight com e sem método, com cabeçalhos pedidos e com `Access-Control-Request-Private-Network`) e por `server/tests/http.rs`)** | pequeno | `server/app.py:186` |
| 3 | ~~**`add_effect` dos overrides com o `ActiveEffect` inteiro**~~ **(resolvido no `consertos-a`: o `src/engine/overrides.rs` monta o `ActiveEffect` do motor com `token_id`, `barrier_origin_id`, `marker_type`, `named_color`, `scope.origin_hex`, `scope.direction`, as formas `line`, `zone` e as demais, `split_axis`/`split_value` e `isolated_hex`, e o id `eff_e_<número>`; o `BASIC_ACTION_STAT_BONUS` passou a entrar no cálculo de valor (`rules::computed_stat_card`, `basic_action_bonus`) em vez de abortar. O item dizia que o override devia recusá-lo, mas o Python não o recusa (aplica o bônus), então o certo era portar. Conferido contra o Python pela fixture `efeitos-completos` (`tools/servidor/gravar_overrides.py`, jogo `efeitos_completos`) em `server/tests/overrides.rs::full_effect_overrides_match_python`. Ainda recusa, de propósito: `granted_passive_effect_id`, `passive_uses_this_turn` e `finishing_steps`, que pedem um leitor de passos em JSON)** | médio | `engine/overrides.py:647` |
| 4 | ~~**As 10 rotas REST de jogada** (e o relógio delas, `timed_rest_mutation`)~~ **(resolvido no `consertos-b`: `server/src/rest_game.rs` e `server/src/live/rest_side.rs`, pela mesma transação (`Live::transact`) dos comandos do WebSocket; ver 3.3 de `docs/pesquisa/servidor-rust.md`. Conferido por `tools/servidor/gravar_rest.py` + `comparar_rest.py` contra o Python: 501 pedidos (cada rota sem token, com token ruim, de outra partida, de espectador, de partida que não existe, 17 corpos tortos, e uma partida respondida só pelo REST com `rollback`, `advance` e `uncommit`) e 381 com `--relogio`, 0 diferenças fora da lista (só o texto do `ctx.error` do `json_invalid`, que vem da biblioteca de JSON de cada lado); e por `server/tests/rest_game.rs`. O `Session::advance_none` é o único trecho de `src/` que o lote tocou, e a sonda achou uma divergência nele: o pedido que continua aberto depois do `advance` tem de manter o `request_id`)** | médio | `server/routes_games.py:167-556` |
| 5 | **Versões de regra 1 a 11** (**em aberto**: o Jonathan vai levantar se há replays ou links antigos a manter; registrado na seção 7 de `docs/pesquisa/servidor-rust.md`): 28 pontos de código em 12 portas (tabela abaixo). Um replay, link ou partida salva gravados com versão menor não abrem no Rust. Só vale se houver log velho para manter | grande | `domain/rules_version.py` e os pontos da tabela |
| 6 | ~~**Autoverificação do log no fim da partida** (`verify_replay` e `GOA2_VERIFY_REPLAYS`)~~ **(resolvido no `consertos-b`: `server/src/verify.rs` e `Registry::verify`, ligada por padrão, `GOA2_VERIFY_REPLAYS=0` desliga; as mesmas linhas do Python (`Replay verified for game <id> (<n> decisions)`, `Replay for game <id> does NOT reconstruct: failed at decision <i> of <n>: ...`). Conferida por `server/tests/share.rs` (a partida acaba, o log confere e o contador de verificadas sobe) e pelo teste de unidade de `verify.rs`)** | pequeno | `server/replay.py:519`, `:602` |
| 7 | ~~**Normalizar relatórios de bug de versões antigas** (sem `decision_index_version`)~~ **(resolvido no `consertos-b`: `server/src/bugs.rs`, `normalize` e `translate_legacy_index`, como `_normalize_decision_index`: o índice que era contagem de linhas do log vira a posição do cursor, na leitura. Conferido por `bugs::tests::a_legacy_report_gets_the_cursor_index_of_its_log_prefix`)** | pequeno | `server/bug_reports.py:93` |
| 8 | ~~`/docs`, `/redoc` e `/openapi.json` do FastAPI e `GOA2_LOG_LEVEL`~~ **(resolvido no `consertos-b`: o `GOA2_LOG_LEVEL` está em `server/src/logging.rs` (os nomes do `logging` do Python, em qualquer caixa; outro texto não deixa o servidor subir); `/docs`, `/redoc` e `/openapi.json` **não** entram, e estão na seção 7 de `docs/pesquisa/servidor-rust.md` como diferença de propósito: o frontend não os usa e gerar o esquema de todas as rotas é desproporcional)** | pequeno | `server/app.py:154`, `:149` |
| 9 | ~~Dois `not_ported!` alcançáveis fora de carta~~ **(resolvido no `consertos-a`: o `BASIC_ACTION_STAT_BONUS` está portado, item 3; o `UPGRADE_PHASE` sem opções, todo herói pendente só com carta de nível III, agora pergunta com a lista vazia como o Python e a resposta de carta, de quem não deve ou sem sentido faz o pedido sair de novo, em vez de abortar. Conferido por `server/tests/overrides.rs::upgrade_without_options_matches_python` (jogo `melhoria_sem_opcoes` de `tools/servidor/gravar_overrides.py`: só um override monta o caso))** | pequeno | `engine/steps/phases.py` (fase de upgrade), `engine/stats.py:259` |

O expurgo de replays por idade (`cleanup_old_replays`, `server/replay.py:838`) já existe no Rust (`Registry::sweep_at`, `server/src/registry.rs`, com `GOA2_REPLAY_TTL_DAYS` e a exceção de partida viva, relatório aberto e link): a lista "Deixado de fora" de `docs/pesquisa/servidor-rust.md` (seção 8, F12) está velha nesse ponto. O Python nunca executou essa limpeza nas sondas (14 linhas de classe 1, item 9 de "Regra não conferida"), então a regra do Rust não foi comparada.

Fora de propósito, não conta como falta: a Cordelia (beta, 18 efeitos e 54 linhas), o herói de teste `rogue`, a IA (`automata/`, `server/bots.py`, `bounded_compute.py`, `workers.py`, `bot_factory.py`, com dono em `docs/pesquisa/bot-no-rust.md`), o save do estado em JSON (`engine/persistence.py`, o Rust guarda o log), a lista de eventos `<id>.json` do `GameLogger` e a migração de links e relatórios de versões antigas do Python.

## Regra não conferida

O que o Python executa e **nenhuma** gravação, caça ou sonda exercitou, e o que o Rust faz que o Python nunca viu. Em ordem do que um grupo encontra primeiro. O tamanho é o do trabalho para conferir (uma fixture ou mesa dirigida, ou uma sonda nova).

| # | O quê | Linhas | Tamanho | Como alcançar |
|---|---|---|---|---|
| 1 | ~~**O Totem da Tali protegendo um lacaio**~~ **(conferido no `consertos-a`: `situacoes-protecao`, jogos `totem-salva-lacaio` (o Totem sai no lugar do lacaio, `MINION_PROTECTED` e as visões iguais) e `protecao-por-descarte` (o protetor pula a oferta, linhas 902-903, e responde com uma carta que não foi oferecida, linha 911, com `crooked`); o Rust bateu de primeira. Sem execução, só guarda: 788, 825, 830, 833, 839 (lacaio sumido, herói sem ficha, ficha que não é ficha ou fora do tabuleiro))** | 13 | pequeno | `engine/steps/combat.py:788, 825-844, 902-911` (`CheckMinionProtectionStep.resolve`): Tali com o Totem na mesa e um ataque a lacaio aliado no alcance |
| 2 | ~~**Empurrão com minas**~~ **(conferido no `consertos-a`: `situacoes-movimento`, jogo `empurrao-com-minas`, as 13 linhas (1306-1309, 1356-1362, 1366-1368) executadas no Python e o Rust bateu de primeira, com o corte do empurrão pela mina do fim do caminho e a mina inimiga no meio)** | 13 | pequeno | `engine/steps/movement.py:1206-1368` (`PushUnitStep.resolve`, em especial 1306-1309 e 1356-1362): empurrar uma unidade por uma linha com mina |
| 3 | ~~**Defesa forçada que joga o movimento da carta**~~ **(conferido só o que o Python v12 alcança, no `consertos-a`: `situacoes-acao`, jogo `defesa-forcada-impedida` (um efeito `TARGET_PREVENTION` de movimento impede o defensor; linhas 1853-1854); o Rust bateu de primeira. Sem execução e sem como alcançar: 1822 (o laço da pilha pula o passo antes do `resolve`), 1831 e 1840-1845 (guardas), 1877-1883 e `_build_primary_movement_steps` 1964-1982 (legado, `rules_version` abaixo de `SHARED_ACTION_LIFECYCLE`, que ninguém joga))** | 18 | pequeno | `engine/steps/movement.py:1822-1982` (`ForceDefenseCardMovementStep`): um efeito que force a defesa com uma carta de movimento |
| 4 | **Ação que aborta com combate já na pilha** (a pilha é limpa até o `ResolveCombatStep`) **(não alcançado no `consertos-a`: precisa de uma carta de defesa primária com um passo obrigatório sem guarda que não tenha candidato; a procura não achou nenhuma (a `unstable_timeline` do Emmitt só roda com uma bandeira ligada e as defesas da Min com bomba de fumaça têm guarda). O Rust tem a limpeza (`clear_to_pending_combat`, `src/engine/mod.rs`) e continua sem conferência contra o Python)** | 8 | médio | `engine/handler.py:154-172` (`_clear_to_pending_combat`) |
| 5 | ~~**Passivas e ultimates de herói que nenhuma partida alcançou**~~ **(conferido no `consertos-a`, `situacoes-ultimatos`: `ultimato-tigerclaw` (`cloak_and_daggers` refazendo o `blink_strike` e a `blend_into_shadows`), `ultimato-snorri` (`_find_card_owner`, linhas 75-84) e `ultimato-min` (`flurry_of_blows` com a `fast_as_lightning`); o Rust bateu de primeira. Sem execução, só guarda ou legado: Tali `should_offer_passive` 651 (guarda) e 663-676 (`rules_version` abaixo de `TARGET_DEFEAT_LOG`); Takahide `on_ultimate_unlocked` 679, 687, 689-690, 692 (inalcançáveis: o fim da rodada devolve as cartas antes de subir de nível); Tigerclaw 1043, 1048, 1054, 1069, 1079-1080, 1089, 1109, 1111; Min 863, 868, 874, 882, 884, 887, 892; Snorri 80, 85, 86)** | 28 | pequeno | `tools/conferencia/gravar_cobertura.py <Herói>` com mais candidatas, ou uma mesa dirigida |
| 6 | ~~**Repetir a ação com efeito que impede a repetição, e o herói sem posição própria (a Razzle, `piece_supply > 0`)**~~ **(conferido o efeito que impede, no `consertos-a`: `situacoes-acao`, jogo `repeticao-proibida` (a Enfeeblement do Dodger contra a Arien; linhas 213, 215, 216, 224); o Rust bateu de primeira. A Razzle não foi alcançada: 210 e 234-254 pedem `can_repeat_action` para o herói de várias peças, e nenhuma carta que repete ação (Min, Tigerclaw e os `MayRepeat*Step` das outras) é da Razzle; o `can_repeat_action_pieces` do Rust (`src/engine/steps/utility.rs`) segue sem conferência)** | 19 | pequeno | `engine/validation_actions.py:210-216, 224, 234-254` (`can_repeat_action`) |
| 7 | ~~**Topologia com forma `LINE` e `ZONE`**~~ **(conferido no `consertos-a` pelo servidor: a fixture `efeitos-completos` (`add_effect` com escopo em linha, em zona, de ponto, de raio e adjacente, e as duas topologias `topology_split` e `topology_isolation`) executa 320, 322-326, 328-330, 332-336, 338, 341-343 de `hex_in_scope` e 253-254 de `get_traversable_neighbors`; o Rust bateu depois de aceitar o efeito inteiro (item 3 de "Falta portar"). Sem execução: 250-252 (o `else` sem `validator`, que nunca acontece), 255 (casa de obstáculo que é o destino) e 345 (o fim da função, depois de todas as formas))** | 11 | médio | `engine/topology.py:250-255, 320-345` (`get_traversable_neighbors`, `hex_in_scope`): NebKher com um efeito de escopo em linha ou em zona |
| 8 | ~~**Respawn com resposta torta ou fora das casas oferecidas**~~ (o pedido volta a ser feito), ficha limpa da casa do respawn e respawn de lacaio sem estoque na faixa **(conferido o que o Python v12 alcança, no `consertos-a`: `situacoes-respawn`, jogos `respawn-torto` (herói com fichas em todas as casas de nascimento, então o pedido oferece as casas vazias mais próximas, 1040-1048; a resposta é uma casa não oferecida, 1078-1079) e `necromancia-torta` (a Necromancy do Dodger, `RespawnMinionAtHexStep` preso à faixa; a casa não oferecida volta a perguntar, 1340-1341); o Rust bateu de primeira. Não alcançados: 1034 e 1084-1088 (legado: antes da versão 11 a ficha não bloqueava a casa e era limpa no respawn; na 12 ela bloqueia e nunca é limpa), 1051-1052 (nenhuma casa vazia nem pela busca), 1072-1073 (casa com campos que não montam um `Hex`), 1100-1101 (a Razzle) e o respawn de lacaio sem estoque na faixa (`_resolve_lane_bound` 1345-1346, 1364-1367, 1373-1376: pede um mapa de duas faixas com o lacaio de outra faixa no limbo, que não foi montado))** | 13 | pequeno | `engine/steps/combat.py:1034, 1051-1088, 1323-1376` (`RespawnHeroStep.resolve`, `RespawnMinionAtHexStep._resolve_lane_bound`); a linha 1034 é do caminho legado (`rules_version` abaixo de 11) |
| 9 | ~~**Reinício do servidor com partida em andamento** (registro, save, limpeza por idade)~~ **(conferido no `consertos-b` contra o Python, 0 diferenças: `tools/servidor/reiniciar.py` joga pelo REST, mata o servidor (SIGKILL no planejamento com uma carta confirmada, com um pedido em aberto e com o desfazer, e SIGTERM no meio de um pedido) e sobe de novo na mesma pasta, gravando as três visões de cada ponto (os dois jogadores e o espectador) antes e depois; o `comparar_rest.py` compara os dois servidores (134 pedidos, e 136 com `--relogio`) e o log de decisões que sobra no fim é igual linha a linha (sem a hora e o motor). Única diferença aceita: o Rust guarda o `request_id` do pedido aberto através do reinício e o Python sorteia outro (`resume_timers`), registrada como `corpo.mesmo_request_id` na seção 7)** | 203 | grande | `server/registry.py`, `engine/persistence.py`, `server/app.py` |
| 10 | ~~**Relógio: retomar a contagem, estourar o prazo de planejamento, parar o relógio no fim da partida**~~ **(conferido no `consertos-b`: (a) **retomar**: `reiniciar.py --relogio` deixa o servidor morto 5 s (mais que a tolerância do comparador) e os dois, Python e Rust, voltam com o relógio de onde parou, sem contar o tempo morto, com o mesmo `active`, `ready_hero_ids` e as alocações de cada jogador; (b) **fim da partida**: `gravar_rest.py --relogio --tipo QUICK 4000` joga uma partida inteira pelo REST (1136 rodadas de jogadas, 3917 pedidos), o relógio vira `FINISHED`, o `active` fica nulo, e as recusas depois do fim (`cards`, `pass`, `cheats/gold` com 409, `rollback` 400, `advance` 200) saem iguais nos dois, 0 diferenças (os tempos do relógio com tolerância de 120 s, distância máxima vista de 26 s: o Python é mais lento e os tempos andam com a duração de cada gravação); (c) **estourar o prazo**: a decisão automática do prazo de resolução (`HOLD`) já era conferida pela sonda `--relogio` da sessão (`timer_timeout` no log, reconstruído em (11)); o prazo de **planejamento** sorteia a carta com `random.SystemRandom()` (não reproduzível entre dois servidores), então só as regras dele são conferidas, decisão a decisão, pelas fixtures `relogio-*` do F6; o ramo `pass` do prazo de planejamento com a mão vazia não tem como acontecer no jogo (a mão não esvazia no planejamento) e ficou sem sonda)** | 37 | médio | `server/time_control.py`, `domain/time_control.py:166` |
| 11 | ~~**Refazer o log com decisão `starting_position`, `pass`, `finish_planning`, `uncommit`, `rollback`, `timer_timeout`, `ov_patch`, `ov_unstick`, `cheat_gold`**~~ **(conferido no `consertos-b`: `comparar_replays.py --so-estado --passo 1` abre cada posição de `/replays/{id}/state` nos dois servidores com o mesmo log, gravado pelo Python, e as visões saem iguais, 0 diferenças, em três logs. (a) `gravar_sessao.py --prejogo --varia --rollback-a-cada 7 --overrides-em 60 --rewind-em 90`: `starting_position` (4), `commit`, `cheat_gold` (3), `finish_planning` (2), `uncommit` (2), `input`, `rollback` (7), `ov_patch` (16), `ov_unstick` (3); (b) `--relogio --varia`: `timer_timeout` (2), com as linhas `clock` e `clock_turn` que o replay ignora; (c) `--passa` (novo): a mão do primeiro herói vai para o descarte por overrides e ele passa a vez, `pass`. Divergência achada e corrigida: a visão de um replay de partida com relógio traz o `time_control` (as regras, para inspeção) e `clock` nulo, como `build_session_from_setup` do Python; o Rust trazia `time_control` nulo (`replays::state_body` recebe o `time_control` do cabeçalho; o teste `a_replay_of_a_timed_game_shows_its_time_control_and_no_clock` falha sem isso). O compartilhamento (`/shared/{token}/state`) usa a mesma função)** | 25 | médio | `server/replay.py:753-830` (`_apply_decision`) |
| 12 | ~~**`PING` com alvo de carta nas zonas `EXTRA`, `ULTIMATE`, `PLAYED`, `DISCARD`, `CAST` e os erros de alvo torto**~~ **(conferido no `consertos-b` contra o Python: `gravar_sessao.py --sala` ganhou 61 alvos de `PING` (as seis zonas dos dois times, índices bons e ruins, zona e herói tortos, casas fora do mapa, com a soma errada, sem `s`, decimais, booleanas e enormes), cada um em uma conexão nova por causa do limite de frequência, e `--razzle` repete com a Razzle (a magia lançada e a segunda carta) contra o Brogan; 0 diferenças fora da lista. A lista tem só três diferenças de texto do erro (o tipo e quem recebe batem): o `ValidationError` do Pydantic para um hex com a soma errada, e o inteiro além de 64 bits numa casa e num índice (seção 7). `server/tests/ping.rs` ganhou o teste com a Razzle)** | 23 | pequeno | `server/ws.py:112-173` |

Do lado do Rust que o Python nunca viu (as diferenças que o comparador exclui de propósito; cada uma já está nas listas (a) a (h) de `docs/pesquisa/servidor-rust.md`, seção 7): 22 variáveis `GOA2_*` que só o Rust lê (por busca no texto: `GOA2_MAX_*`, `GOA2_UNDO`, `GOA2_REPLAY*`, `GOA2_TEXT_LOG*`, `GOA2_COMMAND_QUEUE`, `GOA2_OUT_QUEUE`, `GOA2_BOT_PACE_MS`...), os tetos novos (64 rascunhos, 5.000 relatórios, 10.000 replays na lista, 64 KiB por relatório), os códigos de fechamento 4001 a 4003 e o teto de mensagens por segundo no WebSocket, o isolamento de partida por `catch_unwind`, os limites do modelo compacto (ouro até 65.535, vida e onda até 255) e os `not_ported!`. Não medi a cobertura do Rust (`llvm-cov`): o inverso (linha de Rust que nenhuma fixture executa) fica para a próxima rodada.

## Itens pendentes conferidos

**(i) `Sel::Int` na escolha de caminho de minas da Min: confirmado, e pior do que o item dizia (resolvido, ver item 1 da lista "falta portar").** O frontend `master` (`goa2-frontend`, `src/components/ui/OptionPicker.tsx:133` e `src/components/board3d/hud/PickerDock.tsx:79`) responde a todo `SELECT_OPTION` e `SELECT_NUMBER` com `onSelect(opt.id)`, ou seja, o **id da opção como texto** (`"0"`, `"1"`, `"2"`), e `useGameSocket.ts` o manda sem converter. O Python aceita: `SelectStep` com `TargetType.NUMBER` faz `int(selection)` (`engine/steps/selection.py:372-378`) e o `MinePathChoiceStep` faz `str(selection)` e compara com o índice (`engine/steps/movement.py:696-704`; o comentário do código diz "clients submit the id string itself"). O Rust **recusa**: `selection_from_json` (`src/engine/session.rs:1134`) compara o JSON com `selection_json` de cada opção, que para `Sel::Int(n)` é o **número** `n`, e o texto `"2"` cai nos ramos de texto (escolha, ação, cor, runa, id de entidade, id de carta), nenhum casa, e a resposta vira `InvalidSelection`. Conferido rodando o motor (pedido `SelectNumber` com as opções `[Int(1), Int(2)]`): `2` volta `Some(Int(2))`, `"2"` e `2.0` voltam `None`. As gravações e as sondas nunca pegaram isso porque mandam `selection_value(option)` do Python (o inteiro). Alcança toda carta que pergunta um número: Dodger, Cutter, Ignatia, Emmitt, Trinkets, Mortimer, Hanu, Rowenna e a Mrak (`OfferRockUltimate`), mais o caminho de minas da Min e a distância do espelho da Razzle (`pieces.rs`). Conserto (pequeno, não feito aqui): em `selection_from_json`, se o pedido tem opções `Sel::Int` e a resposta é texto que lê como inteiro (ou número com parte decimal zero), aceitar a opção de mesmo valor, como o `int()` do Python.

**(ii) `add_effect` dos overrides: o que falta em relação ao Python** (`engine/overrides.py:647`, `ActiveEffect.model_validate(args.effect)` aceita o modelo inteiro de `domain/models/effect.py`). O Rust (`src/engine/overrides.rs:1494` em diante) monta o `ActiveEffect` reduzido do motor e **recusa com `invalid_args`** (texto `Invalid effect payload: ... is not supported by this server`): `token_id` (efeito preso a ficha: o aura da Barrier da Trinkets), `granted_passive_effect_id` e `passive_uses_this_turn`, `marker_type`, `split_axis`/`split_value` e `isolated_hex` (topologia da NebKher; os tipos `TOPOLOGY_SPLIT` e `TOPOLOGY_ISOLATION` também), `named_color`, `barrier_origin_id`, `finishing_steps` (o gatilho atrasado guarda passos de verdade), `scope.origin_hex`, `scope.direction` e a forma `line`; o `id` tem de ser `eff_e_<número>` (é o formato do Python, mas um `ActiveEffect` vindo de outro motor não bate), `source_id`/`subject_id`/`scope.origin_id` têm de ser unidades da partida (o `"system"` do Python não existe) e `created_at_turn` cabe em 0..255. O que passa é o que reinstala um efeito comum que expirou cedo (prevenção, imunidade, modificador de valor, escudo de dano). O que não passa é justamente o que o Python permitia para "consertar" efeito de herói com passos ou ficha. Tamanho: médio (`finishing_steps` pede um leitor de passos em JSON, que o Rust não tem). A lista já estava em `docs/pesquisa/servidor-rust.md`, seção 7, item (b); aqui ela é a conferida campo a campo contra o `ActiveEffect` do Python. Um efeito do tipo `BASIC_ACTION_STAT_BONUS` (só a Cordelia o cria) passa no `add_effect` e depois aborta o cálculo do valor num `not_ported!` (`src/engine/rules.rs:234`): a partida é isolada, mas o override devia recusar.

**Resolvido no `consertos-a`** (item 3 de "Falta portar"): o Rust aceita `token_id`, `barrier_origin_id`, `marker_type`, `named_color`, `scope.origin_hex`, `scope.direction`, as formas `line` e `zone`, a topologia (`split_axis`, `split_value`, `isolated_hex`) e o id `eff_e_<número>`, e passou a calcular o `BASIC_ACTION_STAT_BONUS` como o Python (que não o recusa, ao contrário do que este item supunha). Seguem recusados `granted_passive_effect_id`, `passive_uses_this_turn` e `finishing_steps`. A prova é a fixture `efeitos-completos` (`server/tests/overrides.rs::full_effect_overrides_match_python`).

**(iii) `RecursionError` na topologia (defeito 7).** Nada de novo: a caça (1.200 partidas nos 6 mapas, com a NebKher em muitas mesas) acabou sem uma única falha (600 de 600 execuções, 0 falharam): o estouro de pilha de `topology.py` não apareceu. O defeito é raro (1 mesa em 96 na caça que o achou: Widget, NebKher e Hanu contra Takahide, Emmitt e Bain, jogador `group`); esta varredura não verificou se essa mesa saiu no sorteio, só que nenhuma execução falhou. A cobertura não traz nada de novo: o caminho do defeito (`distance`, `are_connected`, `_ignored_for_units`) foi executado, e o que sobra sem execução em `topology.py` são 9 linhas de `hex_in_scope` (as formas `LINE` e `ZONE`, item 7 de "Regra não conferida"). O defeito continua como está em `docs/defeitos-do-python.md`.

## Método

Referência: `/var/www/html/goa2/goa2-backend.wt/ludoroo-ai` (`src/goa2/`, o mesmo commit da conferência). Nada do Python foi alterado e nada foi instalado no `.venv` dele (o `coverage.py` 7.13.5 já estava lá). As ferramentas ficam em `tools/varredura/`, cada uma com o uso no topo.

**Parte 1, inventário** (`inventario.py`, `rust_index.py`, `julgamentos.py`). Lê o `src/goa2/` por `ast` e, para o que só existe em execução (os `Enum`, o registro de efeitos, o OpenAPI do FastAPI), pelo próprio Python da referência. Procura cada nome no Rust sem comentários nem literais de texto fora de lugar (`rust_index.py` separa código de comentário e de texto). Seis assuntos:

- **tipos**: cada valor de cada `Enum` de regra contra a variante de `enum` (nome sem `_`, sem o sufixo `Step`/`Filter`) ou o texto entre aspas no Rust. `StepType` e `FilterType` se ligam às classes pelo `type` padrão de cada uma.
- **efeitos**: os 618 `effect_id` registrados contra os braços `"id" =>` do `HeroEffects` de cada herói, gancho a gancho (o id tem de estar no corpo da função do gancho; quando só aparece no arquivo é "gancho fora do corpo": tabela de ids, `if id != ...`).
- **api**: as rotas do OpenAPI e as de WebSocket do FastAPI contra os `.route(...)` do axum; os `type` das mensagens de `ws.py` e `draft_ws.py`; os campos de cada modelo de pedido (`server/models.py`).
- **simbolos**: todo módulo, classe e função de `src/goa2/` contra o Rust (nome em código ou comentário, módulo dono, ou veredito escrito à mão em `julgamentos.py`). Classes: (a) portado, (b) falta portar, (c) fora de propósito (beta, ferramenta, IA com dono em `bot-no-rust.md`, caminho legado, formato de save do Python), (d) código morto no Python. O que o nome não acha mas alguma gravação **executou** (`--cobertura`) conta como portado com outro nome: as partidas conferidas refazem a decisão no Rust.
- **naoportado**: os `not_ported!` do Rust.
- **versoes**: as 12 portas de `rules_version.py` e onde cada uma é lida.

**Parte 2, cobertura** (`cobertura_partidas.py`, `cobertura_servidor.py`, `relatorio_cobertura.py`). `coverage.py` em modo paralelo (`core = sysmon`, sem custo mensurável no Python 3.14: as saídas das partidas ficaram idênticas às de antes), um arquivo de dados por processo, juntado com `coverage combine --keep` numa pasta temporária. Três fontes:

- **fixtures**: as 119 execuções do `FIXTURES` de `tools/conferencia/regravar_fixtures.py` (com as visões ligadas, como no original) mais o `gravar_empurrao.py`, com a saída num temporário;
- **caça**: `--seed-base 900`, 200 partidas por mapa nos 6 mapas (100 execuções de 2 sementes por mapa), com 1 a 3 heróis por lado nos mapas de uma faixa e até 5 nos de duas, `QUICK` e `LONG`, e os 4 jogadores do `--agent` do `trace_games.py`, sem as visões;
- **servidor**: o servidor Python sobe sob o `coverage` e recebe as sondas de `tools/servidor/`: `gravar_sessao.py` (jogo, desfazer, rewind, relógio, pré-jogo, sala e overrides), `gravar_draft.py`, `gravar_bots.py` (os 3 cenários), `comparar_replays.py` e `jogar_ate_o_fim.py` contra o mesmo servidor (só para exercitar replay, link e relatório), `sonda_limite.py`; e `gravar_prejogo.py`, `gravar_relogio.py` e `gravar_overrides.py`, que montam o jogo à mão e rodam sob o `coverage run` direto.

Cada função de `engine/`, `domain/`, `scripts/` dos heróis, `server/` e `draft/` recebe a conta de linhas executáveis não executadas e uma classe: **1** regra alcançável que nunca foi exercitada; **2** beta (Cordelia); **3** defesa ou código morto (só `raise`, retorno vazio, log; ou sem referência em `src/`); **4** só de ferramenta ou de IA (referenciada só por `automata/`). A classe sai, nesta ordem, de `julgamentos.NAO_COBERTO` (veredito à mão, com o motivo e como alcançar), do módulo e de regras automáticas; o que sobra aparece como `1?` e é revisado antes de ir para o relatório.

**Parte 3, itens pendentes**: lidos no código do Rust e do frontend `master`, e o primeiro conferido rodando o motor (um programa de teste fora do repo, que monta um pedido `SelectNumber` e passa a ele o texto e o número).

## O que a varredura não olhou

- **O reinício do Python** (registro, save em JSON, limpeza por idade): nenhuma sonda reinicia o servidor Python; o `matar_e_continuar.py` só roda no Rust. São 203 linhas de classe 1.
- **Logs de versões de regra antigas** (1 a 11): as 12 portas ficam no código, mas toda gravação é da versão 12. A cobertura de um caminho legado não prova nada sobre o Rust, que só joga a 12.
- **Cobertura de linha, não de ramo nem de valor**: uma linha executada pode ter tomado só um dos caminhos, e a conferência compara decisão a decisão, não todo valor possível. Medir ramo (`branch = True`) custa mais e não foi feito.
- **Código que roda fora do processo medido.** O servidor assa links e confere o log em processos filhos; para esses medi com `concurrency = multiprocessing`, mas só nas sondas de replay (as outras sondas, que também disparam a conferência no fim da partida, rodaram antes e sem isso). O que a IA roda em processos de busca (`bounded_compute.py`, `workers.py`) não foi medido e está na classe 4.
- **A IA** (`automata/`, bots de busca): fora de propósito, com dono em `docs/pesquisa/bot-no-rust.md`. As linhas de `server/bots.py` e do resto de `server/` que só a IA chama são a classe 4 (266 linhas).
- **O Rust**: não medi `llvm-cov`. As tabelas dizem o que o Python faz sem par no Rust, não o que o Rust executa sem ter sido conferido.
- **O frontend**: li o código do `master` (`OptionPicker.tsx`, `PickerDock.tsx`, `useGameSocket.ts`, `src/api/`) e não o rodei contra o Rust; a recusa do texto numérico foi provada rodando o motor, não o navegador.
- **Os nomes**: o inventário procura nomes e literais no Rust. Um valor que o Rust escreve de outro jeito sem nenhum dos dois cai como "sem par" (falso positivo, revisto à mão nesta rodada); o contrário (um nome que existe no Rust mas faz outra coisa) o inventário não vê, e a conferência das partidas é quem pega. Os 1.652 símbolos "portados" são por nome, por módulo dono ou por terem sido executados nas gravações que o Rust refaz.
- **O servidor do Rust contra o Python nas sondas**: as sondas desta varredura rodaram só contra o Python. A conferência Rust contra Python é a das sondas de `tools/servidor/`, já feita nas fatias F4 a F13.
- **Rogue** (herói de teste do Python, fora do registro) e a **Cordelia** (beta): fora.

## Tabelas geradas

As duas partes abaixo são geradas por `tools/varredura/inventario.py --atualizar docs/varredura-python.md` e `tools/varredura/relatorio_cobertura.py --atualizar docs/varredura-python.md`. Não edite à mão: o veredito de cada linha fica em `tools/varredura/julgamentos.py`.

<!-- varredura:inicio -->
### Tipos fechados (os `Enum` do Python)

Cada valor é procurado no Rust como variante de `enum` (nome sem `_`, sem o sufixo `Step` ou `Filter`) ou como texto entre aspas (o valor ou o nome). Quem não tem nenhum dos dois é um achado, listado abaixo com a classificação.

| Enum | Módulo | Valores | Com par | Enum Rust (valores) | Sem par |
|---|---|---|---|---|---|
| `ActionType` | `domain.models.enums` | 8 | 8 | `Action` (8), `Stat` (3) | 0 |
| `AffectsFilter` | `domain.models.effect` | 9 | 9 | `AffectsFilter` (8) | 0 |
| `CardColor` | `domain.models.enums` | 6 | 6 | `Color` (6), `Team` (2) | 0 |
| `CardContainerType` | `domain.models.enums` | 4 | 4 | `Zone` (4), `CardContainer` (4), `CardState` (3) | 0 |
| `CardKnowledgeStatus` | `domain.card_knowledge` | 4 | 0 | só em texto | 4 |
| `CardState` | `domain.models.enums` | 10 | 10 | `CardState` (10), `Zone` (3), `CardContainer` (3) | 0 |
| `CardTier` | `domain.models.enums` | 5 | 5 | `Tier` (5) | 0 |
| `ClockKind` | `domain.time_control` | 4 | 4 | `ClockKind` (4), `Phase` (3), `Pool` (3) | 0 |
| `ClockStatus` | `domain.time_control` | 5 | 5 | `ClockStatus` (5) | 0 |
| `DisplacementType` | `domain.models.enums` | 4 | 4 | `DisplacementType` (4), `PositionRecord` (2) | 0 |
| `DraftActionType` | `draft.models` | 2 | 2 | `Action` (2) | 0 |
| `DraftStatus` | `draft.models` | 4 | 4 | `Status` (4) | 0 |
| `DurationType` | `domain.models.effect` | 4 | 4 | `DurationType` (4) | 0 |
| `EffectType` | `domain.models.effect` | 29 | 29 | `EffectType` (29) | 0 |
| `FilterType` | `domain.models.enums` | 53 | 53 | `Filter` (49), `Bound` (6), `AuraFilter` (2) | 0 |
| `GameEventType` | `domain.events` | 38 | 38 | `EventType` (38) | 0 |
| `GamePhase` | `domain.models.enums` | 7 | 7 | `Phase` (7), `ClockKind` (3), `Pool` (2) | 0 |
| `GameType` | `domain.models.enums` | 2 | 2 | `GameType` (2) | 0 |
| `HexDirection` | `domain.hex` | 6 | 6 | só em texto | 0 |
| `InputRequestType` | `domain.input` | 22 | 13 | `ReqKind` (13) | 9 |
| `MarkerType` | `domain.models.marker` | 3 | 3 | `MarkerType` (3) | 0 |
| `MinionType` | `domain.models.enums` | 3 | 3 | `MinionType` (3), `Blocks` (2) | 0 |
| `PassiveTrigger` | `domain.models.enums` | 16 | 16 | `Trigger` (16) | 0 |
| `ResolutionStep` | `domain.models.enums` | 3 | 0 | só em texto | 3 |
| `RuneType` | `domain.models.enums` | 4 | 4 | `Rune` (4) | 0 |
| `SessionResultType` | `engine.session` | 4 | 4 | `ResultType` (4) | 0 |
| `Shape` | `domain.models.effect` | 6 | 6 | `Shape` (6) | 0 |
| `SpawnType` | `domain.models.spawn` | 2 | 2 | `SpawnKind` (2), `EntityKind` (2), `UnitKind` (2) | 0 |
| `StatType` | `domain.models.enums` | 6 | 6 | `Stat` (6), `Action` (3) | 0 |
| `StepType` | `domain.models.enums` | 139 | 130 | `Step` (129), `Args` (2) | 9 |
| `TargetType` | `domain.models.enums` | 6 | 6 | `TargetType` (5), `V` (4), `Val` (2) | 0 |
| `TeamColor` | `domain.models.enums` | 2 | 2 | `Color` (2), `Team` (2), `Face` (1) | 0 |
| `TokenType` | `domain.models.enums` | 15 | 15 | `TokenType` (15) | 0 |

**`CardKnowledgeStatus` sem par (4):** `EXACT` (c: conhecimento de cartas da IA (`heuristic_agent`), com dono em `bot-no-rust.md`), `INFERRED` (c: conhecimento de cartas da IA (`heuristic_agent`), com dono em `bot-no-rust.md`), `UNAVAILABLE` (c: conhecimento de cartas da IA (`heuristic_agent`), com dono em `bot-no-rust.md`), `INCONSISTENT` (c: conhecimento de cartas da IA (`heuristic_agent`), com dono em `bot-no-rust.md`)

**`InputRequestType` sem par (9):** `NONE` (d: devolvido por `GameState.awaiting_input_type` sem pedido; nunca vai ao cliente), `ACTION_CHOICE` (d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam), `MOVEMENT_HEX` (d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam), `DEFENSE_CARD` (d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam), `TIE_BREAKER` (d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam), `SELECT_ALLY` (d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam), `FAST_TRAVEL_DESTINATION` (d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam), `SELECT_ENEMY` (d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam), `UPGRADE_CHOICE` (d: nenhum passo do jogo emite; só a IA (`automata`) e o `scripts/playtest.py` o citam)

**`ResolutionStep` sem par (3):** `NONE` (d: enum que nenhum código lê), `ACTING` (d: enum que nenhum código lê), `WAITING_FOR_INPUT` (d: enum que nenhum código lê)

**`StepType` sem par (9):** `GENERIC` (d: valor sem classe de passo no Python), `CREATE_MODIFIER` (d: valor sem classe de passo no Python), `DRAW_CARD` (d: valor sem classe de passo no Python), `RESPAWN_MINION` (d: a classe existe, ninguém a monta (o jogo usa `RESPAWN_MINION_AT_HEX`)), `ASK_CONFIRMATION` (d: só um teste do Python (`tests/engine/test_rollback.py`) a monta), `CANCEL_EFFECTS` (d: só o exemplo da docstring a monta), `LOSE_COINS` (c: só a Cordelia (beta) os monta), `REVEAL_HAND_CARD` (c: só a Cordelia (beta) os monta), `RESTORE_CARD_INITIATIVE` (c: caminho legado (`rules_version` abaixo de `HURRY_UP_INITIATIVE_OVERRIDE`); o Rust só joga a 12)

### Efeitos de carta (os `effect_id` registrados)

618 ids registrados no Python (cartas, itens, feitiços e fichas; `CardEffectRegistry`). Para cada gancho que o efeito sobrescreve (`build_steps`, `build_defense_steps`, `build_on_block_steps`, `get_passive_steps`, `should_offer_passive`, `get_action_prevention_reason`, `on_ultimate_unlocked`), procura-se o id como texto no corpo da função do gancho no `HeroEffects` do herói. "Ids com texto" são os ids que aparecem como texto no Rust; "Gancho fora do corpo" conta os ganchos cujo id está no arquivo do herói mas não no corpo da função (tabela de ids, `if id != ...`; a conferência das partidas é quem confirma); "Sem gancho" são os que não aparecem em lugar nenhum.

| Módulo | Efeitos | Ganchos (Py) | Ids com texto | Gancho fora do corpo | Sem gancho | Nota |
|---|---|---|---|---|---|---|
| `arien_effects` | 18 | 19 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/arien.rs` (os ids estão na tabela de efeitos) |
| `bain_effects` | 18 | 14 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/bain.rs` (os ids estão na tabela de efeitos) |
| `brogan_effects` | 18 | 18 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/brogan.rs` (os ids estão na tabela de efeitos) |
| `brynn_effects` | 17 | 2 | 17 | 0 | 0 | auxiliar do herói: portado em `src/effects/brynn.rs` (os ids estão na tabela de efeitos) |
| `cordelia_effects` | 18 | 6 | 0 | 0 | 5 | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `cutter_effects` | 18 | 5 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/cutter.rs` (os ids estão na tabela de efeitos) |
| `dodger_effects` | 18 | 10 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/dodger.rs` (os ids estão na tabela de efeitos) |
| `emmitt_effects` | 18 | 11 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/emmitt.rs` (os ids estão na tabela de efeitos) |
| `garrus_effects` | 18 | 7 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/garrus.rs` (os ids estão na tabela de efeitos) |
| `gydion_effects` | 40 | 42 | 40 | 16 | 0 | auxiliar do herói: portado em `src/effects/gydion.rs` (os ids estão na tabela de efeitos) |
| `hanu_effects` | 18 | 3 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/hanu.rs` (os ids estão na tabela de efeitos) |
| `ignatia_effects` | 17 | 1 | 17 | 0 | 0 | auxiliar do herói: portado em `src/effects/ignatia.rs` (os ids estão na tabela de efeitos) |
| `min_effects` | 18 | 20 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/min.rs` (os ids estão na tabela de efeitos) |
| `misa_effects` | 18 | 7 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/misa.rs` (os ids estão na tabela de efeitos) |
| `mortimer_effects` | 18 | 18 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/mortimer.rs` (os ids estão na tabela de efeitos) |
| `mrak_effects` | 17 | 13 | 17 | 0 | 0 | auxiliar do herói: portado em `src/effects/mrak.rs` (os ids estão na tabela de efeitos) |
| `nebkher_effects` | 18 | 12 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/nebkher.rs` (os ids estão na tabela de efeitos) |
| `razzle_effects` | 18 | 18 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/razzle.rs` (os ids estão na tabela de efeitos) |
| `rogue_effects` | 3 | 3 | 0 | 0 | 0 | herói de teste do Python (fora do registro de heróis; só `tests/` o cria) |
| `rowenna_effects` | 18 | 14 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/rowenna.rs` (os ids estão na tabela de efeitos) |
| `sabina_effects` | 18 | 20 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/sabina.rs` (os ids estão na tabela de efeitos) |
| `silverarrow_effects` | 18 | 11 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/silverarrow.rs` (os ids estão na tabela de efeitos) |
| `snorri_effects` | 18 | 5 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/snorri.rs` (os ids estão na tabela de efeitos) |
| `swift_effects` | 18 | 9 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/swift.rs` (os ids estão na tabela de efeitos) |
| `takahide_effects` | 20 | 5 | 20 | 0 | 0 | auxiliar do herói: portado em `src/effects/takahide.rs` (os ids estão na tabela de efeitos) |
| `tali_effects` | 18 | 11 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/tali.rs` (os ids estão na tabela de efeitos) |
| `tigerclaw_effects` | 18 | 24 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/tigerclaw.rs` (os ids estão na tabela de efeitos) |
| `trinkets_effects` | 18 | 6 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/trinkets.rs` (os ids estão na tabela de efeitos) |
| `ursafar_effects` | 18 | 16 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/ursafar.rs` (os ids estão na tabela de efeitos) |
| `wasp_effects` | 18 | 20 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/wasp.rs` (os ids estão na tabela de efeitos) |
| `whisper_effects` | 18 | 13 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/whisper.rs` (os ids estão na tabela de efeitos) |
| `widget_effects` | 18 | 18 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/widget.rs` (os ids estão na tabela de efeitos) |
| `wuk_effects` | 18 | 16 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/wuk.rs` (os ids estão na tabela de efeitos) |
| `xargatha_effects` | 18 | 18 | 18 | 0 | 0 | auxiliar do herói: portado em `src/effects/xargatha.rs` (os ids estão na tabela de efeitos) |

Ganchos sem nenhum texto no Rust:

| Módulo | Efeito | Tipo | Gancho | Classe | Nota |
|---|---|---|---|---|---|
| `cordelia_effects` | `bewitch` | carta | `build_steps` | c | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `cordelia_effects` | `jinx` | carta | `build_steps` | c | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `cordelia_effects` | `jinx` | carta | `get_passive_steps` | c | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `cordelia_effects` | `jinx` | carta | `should_offer_passive` | c | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `cordelia_effects` | `witching_hour` | carta | `get_action_prevention_reason` | c | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |

### API: rotas REST e WebSocket

As rotas do Python vêm do `app.openapi()` e das rotas de WebSocket do FastAPI; as do Rust, dos `.route(...)` do axum (`server/src/lib.rs`).

| Rota (Python) | Resumo | Dono no Rust |
|---|---|---|
| `GET /bug-reports` | List Bug Reports | `server/src/rest_bugs.rs (rest_bugs::list)` |
| `PATCH /bug-reports/{report_id}` | Update Bug Report | `server/src/rest_bugs.rs (rest_bugs::update)` |
| `DELETE /bug-reports/{report_id}` | Delete Bug Report | `server/src/rest_bugs.rs (rest_bugs::delete)` |
| `POST /drafts` | Create Draft | `server/src/rest_draft.rs (rest_draft::create)` |
| `GET /drafts/maps` | List Maps | `server/src/rest.rs (rest::draft_maps)` |
| `GET /drafts/modes` | List Modes | `server/src/rest_draft.rs (rest_draft::modes)` |
| `GET /drafts/{draft_id}` | Get Draft | `server/src/rest_draft.rs (rest_draft::get)` |
| `POST /drafts/{draft_id}/action` | Draft Action | `server/src/rest_draft.rs (rest_draft::action)` |
| `POST /drafts/{draft_id}/captain` | Set Captain | `server/src/rest_draft.rs (rest_draft::captain)` |
| `POST /drafts/{draft_id}/claim` | Claim Hero | `server/src/rest_draft.rs (rest_draft::claim)` |
| `POST /drafts/{draft_id}/join` | Join Draft | `server/src/rest_draft.rs (rest_draft::join)` |
| `POST /drafts/{draft_id}/leave-team` | Leave Team | `server/src/rest_draft.rs (rest_draft::leave_team)` |
| `POST /drafts/{draft_id}/randomize-teams` | Randomize Teams | `server/src/rest_draft.rs (rest_draft::randomize_teams)` |
| `PATCH /drafts/{draft_id}/settings` | Update Settings | `server/src/rest_draft.rs (rest_draft::settings)` |
| `POST /drafts/{draft_id}/start` | Start Draft | `server/src/rest_draft.rs (rest_draft::start)` |
| `POST /drafts/{draft_id}/team` | Set Team | `server/src/rest_draft.rs (rest_draft::team)` |
| `POST /games` | Create Game | `server/src/rest.rs (rest::create_game)` |
| `GET /games/{game_id}` | Get Game View | `server/src/rest_game.rs` |
| `POST /games/{game_id}/advance` | Advance | `server/src/rest_game.rs` |
| `POST /games/{game_id}/bug-reports` | Submit Bug Report | `server/src/rest_bugs.rs (rest_bugs::submit)` |
| `POST /games/{game_id}/cards` | Commit Card | `server/src/rest_game.rs` |
| `POST /games/{game_id}/cheats/gold` | Give Gold Cheat | `server/src/rest_game.rs` |
| `POST /games/{game_id}/input` | Submit Input | `server/src/rest_game.rs` |
| `GET /games/{game_id}/overrides/history` | Get Override History | `server/src/rest.rs (rest::overrides_history)` |
| `POST /games/{game_id}/pass` | Pass Turn | `server/src/rest_game.rs` |
| `POST /games/{game_id}/planning-done` | Planning Done | `server/src/rest_game.rs` |
| `POST /games/{game_id}/ready` | Set Ready | `server/src/rest_game.rs` |
| `POST /games/{game_id}/rollback` | Rollback Action | `server/src/rest_game.rs` |
| `POST /games/{game_id}/share` | Create Player Share | `server/src/rest_replay.rs (rest_replay::create_player_share)` |
| `GET /games/{game_id}/spectator-token` | Get Spectator Token | `server/src/rest.rs (rest::spectator_token)` |
| `POST /games/{game_id}/uncommit` | Uncommit Card | `server/src/rest_game.rs` |
| `GET /heroes` | List Heroes | `server/src/rest.rs (rest::heroes)` |
| `GET /heroes/metadata` | List Hero Metadata | `server/src/rest.rs (rest::heroes_metadata)` |
| `GET /overrides/schema` | Get Override Schema | `server/src/rest.rs (rest::overrides_schema)` |
| `GET /replays` | List Replays | `server/src/rest_replay.rs (rest_replay::list_replays)` |
| `GET /replays/{game_id}` | Get Replay Meta | `server/src/rest_replay.rs (rest_replay::replay_meta)` |
| `POST /replays/{game_id}/share` | Create Share | `server/src/rest_replay.rs (rest_replay::create_replay_share)` |
| `GET /replays/{game_id}/state` | Get Replay State | `server/src/rest_replay.rs (rest_replay::replay_state)` |
| `GET /shared/{token}` | Get Shared Meta | `server/src/rest_replay.rs (rest_replay::shared_meta)` |
| `GET /shared/{token}/state` | Get Shared State | `server/src/rest_replay.rs (rest_replay::shared_state)` |
| `GET /shares` | List Shares | `server/src/rest_replay.rs (rest_replay::list_shares)` |
| `DELETE /shares/{token}` | Revoke Share | `server/src/rest_replay.rs (rest_replay::revoke_share)` |
| `WS /games/{game_id}/ws` | WebSocket | `server/src/ws.rs (ws::game_ws)` |
| `WS /drafts/{draft_id}/ws` | WebSocket | `server/src/draft_ws.rs (draft_ws::draft_ws)` |

### API: mensagens do WebSocket

Tipos de `type` tratados (`msg_type == ...`) e enviados (`{"type": ...}`) em `server/ws.py` e `server/draft_ws.py`, procurados como texto no Rust.

| Socket | Sentido | Tipo | Rust |
|---|---|---|---|
| partida | cliente -> servidor | `CANCEL_OVERRIDE` | ok |
| partida | cliente -> servidor | `CHEATS_GOLD` | ok |
| partida | cliente -> servidor | `COMMIT_CARD` | ok |
| partida | cliente -> servidor | `FINISH_PLANNING` | ok |
| partida | cliente -> servidor | `GET_VIEW` | ok |
| partida | cliente -> servidor | `PASS_TURN` | ok |
| partida | cliente -> servidor | `PING` | ok |
| partida | cliente -> servidor | `POINTER` | ok |
| partida | cliente -> servidor | `PROPOSE_OVERRIDE` | ok |
| partida | cliente -> servidor | `ROLLBACK` | ok |
| partida | cliente -> servidor | `SET_READY` | ok |
| partida | cliente -> servidor | `STARTING_POSITION` | ok |
| partida | cliente -> servidor | `SUBMIT_INPUT` | ok |
| partida | cliente -> servidor | `UNCOMMIT_CARD` | ok |
| partida | cliente -> servidor | `VOTE_OVERRIDE` | ok |
| partida | servidor -> cliente | `ACTION_RESULT` | ok |
| partida | servidor -> cliente | `ERROR` | ok |
| partida | servidor -> cliente | `OVERRIDE_PROPOSED` | ok |
| partida | servidor -> cliente | `OVERRIDE_RESOLVED` | ok |
| partida | servidor -> cliente | `OVERRIDE_UPDATED` | ok |
| partida | servidor -> cliente | `PING` | ok |
| partida | servidor -> cliente | `PLAYER_LINK_REVEALED` | ok |
| partida | servidor -> cliente | `POINTER` | ok |
| partida | servidor -> cliente | `READY_UPDATED` | ok |
| partida | servidor -> cliente | `STARTING_POSITION_UPDATED` | ok |
| partida | servidor -> cliente | `STATE_UPDATE` | ok |
| draft | cliente -> servidor | `GET_VIEW` | ok |
| draft | servidor -> cliente | `ERROR` | ok |
| draft | servidor -> cliente | `STATE_UPDATE` | ok |

### API: campos dos corpos

Campo de cada modelo de pedido, procurado como texto ou identificador no Rust (`server/src/`).

| Modelo | Campo | Rust |
|---|---|---|
| `CreateGameRequest` | `map_name` | ok |
| `CreateGameRequest` | `red_heroes` | ok |
| `CreateGameRequest` | `blue_heroes` | ok |
| `CreateGameRequest` | `cheats_enabled` | ok |
| `CreateGameRequest` | `game_type` | ok |
| `CreateGameRequest` | `time_control` | ok |
| `CreateGameRequest` | `player_names` | ok |
| `CreateGameRequest` | `bots` | ok |
| `CreateBotSpec` | `kind` | ok |
| `CreateBotSpec` | `search` | ok |
| `CreateDraftRequest` | `host_name` | ok |
| `CreateDraftRequest` | `map_name` | ok |
| `CreateDraftRequest` | `game_type` | ok |
| `CreateDraftRequest` | `draft_mode` | ok |
| `CreateDraftRequest` | `cheats_enabled` | ok |
| `CreateDraftRequest` | `max_hero_stars` | ok |
| `CreateDraftRequest` | `time_control` | ok |
| `UpdateDraftSettingsRequest` | `map_name` | ok |
| `UpdateDraftSettingsRequest` | `game_type` | ok |
| `UpdateDraftSettingsRequest` | `draft_mode` | ok |
| `UpdateDraftSettingsRequest` | `cheats_enabled` | ok |
| `UpdateDraftSettingsRequest` | `max_hero_stars` | ok |
| `UpdateDraftSettingsRequest` | `time_control` | ok |
| `JoinDraftRequest` | `display_name` | ok |
| `SetTeamRequest` | `team` | ok |
| `SetCaptainRequest` | `player_id` | ok |
| `DraftActionRequest` | `hero` | ok |
| `ClaimHeroRequest` | `hero` | ok |
| `SubmitBugReportRequest` | `title` | ok |
| `SubmitBugReportRequest` | `description` | ok |
| `CommitCardRequest` | `card_id` | ok |
| `SubmitInputRequest` | `request_id` | ok |
| `SubmitInputRequest` | `selection` | ok |
| `GiveGoldRequest` | `hero_id` | ok |
| `GiveGoldRequest` | `amount` | ok |
| `ReadyRequest` | `ready` | ok |

### Módulos, classes e funções de `src/goa2/`

Cada classe, função de módulo e método (fora os triviais: `__x__`, `model_*` e os de até 2 linhas) é procurado no Rust: a palavra exata, ou sem `_`/sem o sufixo `Step`/`Filter`, em código ou em comentário (o Rust cita o nome do Python). Método sem nome único conta como portado se o nome aparece num arquivo que cita a classe. Classes: **a** portado, **b** falta portar, **c** fora de propósito, **d** código morto no Python (nenhuma referência em `src/`); as do tipo **c** e **d** levam o motivo. "Dono no Rust" são os arquivos que citam o módulo (entre parênteses, quantas citações).

| Módulo | Linhas | Símbolos | a | b | c | d | Dono no Rust (citações) |
|---|---|---|---|---|---|---|---|
| `__init__.py` | 0 | 0 | 0 | 0 | 0 | 0 | - |
| `bootstrap.py` | 22 | 1 | 0 | 0 | 1 | 0 | - |
| `data/heroes/__init__.py` | 39 | 0 | 0 | 0 | 0 | 0 | - |
| `data/heroes/arien.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/bain.py` | 313 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/brogan.py` | 307 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/brynn.py` | 312 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/cordelia.py` | 317 | 1 | 0 | 0 | 1 | 0 | - |
| `data/heroes/cutter.py` | 308 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/dodger.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/emmitt.py` | 316 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/garrus.py` | 313 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/gydion.py` | 586 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/hanu.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/ignatia.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/knight.py` | 64 | 1 | 0 | 0 | 1 | 0 | - |
| `data/heroes/min.py` | 311 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/misa.py` | 304 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/mortimer.py` | 322 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/mrak.py` | 308 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/nebkher.py` | 317 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/razzle.py` | 310 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/registry.py` | 141 | 7 | 7 | 0 | 0 | 0 | - |
| `data/heroes/rogue.py` | 97 | 1 | 0 | 0 | 1 | 0 | - |
| `data/heroes/rowenna.py` | 315 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/sabina.py` | 318 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/silverarrow.py` | 315 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/snorri.py` | 305 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/swift.py` | 315 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/takahide.py` | 344 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/tali.py` | 313 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/tigerclaw.py` | 302 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/trinkets.py` | 315 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/ursafar.py` | 304 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/wasp.py` | 299 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/whisper.py` | 320 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/widget.py` | 314 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/wuk.py` | 316 | 1 | 1 | 0 | 0 | 0 | - |
| `data/heroes/xargatha.py` | 300 | 1 | 1 | 0 | 0 | 0 | - |
| `domain/__init__.py` | 0 | 0 | 0 | 0 | 0 | 0 | - |
| `domain/board.py` | 152 | 13 | 13 | 0 | 0 | 0 | `src/domain/board.rs` (1) |
| `domain/card_knowledge.py` | 281 | 14 | 0 | 0 | 14 | 0 | - |
| `domain/events.py` | 88 | 3 | 3 | 0 | 0 | 0 | `src/domain/wire.rs` (2) |
| `domain/factory.py` | 58 | 3 | 3 | 0 | 0 | 0 | - |
| `domain/hex.py` | 281 | 17 | 16 | 0 | 0 | 1 | `src/domain/board.rs` (2) |
| `domain/input.py` | 406 | 12 | 11 | 0 | 0 | 1 | `src/engine/mod.rs` (2), `src/domain/wire.rs` (1) |
| `domain/models/__init__.py` | 77 | 0 | 0 | 0 | 0 | 0 | - |
| `domain/models/base.py` | 41 | 4 | 4 | 0 | 0 | 0 | `src/domain/state.rs` (1) |
| `domain/models/card.py` | 315 | 21 | 12 | 0 | 9 | 0 | `src/engine/rules.rs` (1) |
| `domain/models/effect.py` | 320 | 7 | 7 | 0 | 0 | 0 | `src/engine/active.rs` (1) |
| `domain/models/enums.py` | 359 | 18 | 18 | 0 | 0 | 0 | `src/data.rs` (1), `src/engine/active.rs` (1), `src/engine/steps/selection.rs` (1) |
| `domain/models/marker.py` | 105 | 7 | 7 | 0 | 0 | 0 | `src/domain/state.rs` (1) |
| `domain/models/spawn.py` | 38 | 3 | 2 | 0 | 1 | 0 | - |
| `domain/models/spell.py` | 100 | 6 | 2 | 0 | 4 | 0 | - |
| `domain/models/team.py` | 28 | 2 | 2 | 0 | 0 | 0 | - |
| `domain/models/token.py` | 45 | 1 | 1 | 0 | 0 | 0 | - |
| `domain/models/unit.py` | 368 | 19 | 16 | 0 | 0 | 3 | `src/engine/end_phase.rs` (1), `src/domain/state.rs` (1), `src/engine/phases.rs` (1) |
| `domain/rules_version.py` | 23 | 0 | 0 | 0 | 0 | 0 | `src/engine/replay.rs` (1) |
| `domain/state.py` | 819 | 51 | 45 | 0 | 4 | 2 | `src/domain/state.rs` (1) |
| `domain/tile.py` | 37 | 2 | 2 | 0 | 0 | 0 | - |
| `domain/time_control.py` | 451 | 23 | 23 | 0 | 0 | 0 | `src/engine/clock.rs` (1) |
| `domain/types.py` | 8 | 0 | 0 | 0 | 0 | 0 | - |
| `domain/views.py` | 694 | 16 | 16 | 0 | 0 | 0 | `src/domain/view.rs` (1) |
| `draft/__init__.py` | 0 | 0 | 0 | 0 | 0 | 0 | - |
| `draft/errors.py` | 45 | 11 | 11 | 0 | 0 | 0 | - |
| `draft/models.py` | 63 | 6 | 6 | 0 | 0 | 0 | - |
| `draft/modes.py` | 179 | 13 | 13 | 0 | 0 | 0 | `server/src/draft.rs` (1) |
| `draft/service.py` | 264 | 18 | 18 | 0 | 0 | 0 | `server/src/draft.rs` (1) |
| `engine/__init__.py` | 0 | 0 | 0 | 0 | 0 | 0 | - |
| `engine/effect_manager.py` | 430 | 18 | 14 | 0 | 1 | 3 | `src/engine/active.rs` (1) |
| `engine/effects.py` | 526 | 29 | 25 | 0 | 4 | 0 | `src/effects/mod.rs` (2) |
| `engine/filters.py` | 182 | 0 | 0 | 0 | 0 | 0 | - |
| `engine/filters_base.py` | 101 | 9 | 3 | 0 | 6 | 0 | `src/engine/filters/mod.rs` (1) |
| `engine/filters_cards.py` | 153 | 10 | 10 | 0 | 0 | 0 | `src/engine/filters/turn.rs` (1), `src/engine/filters/cards.rs` (1), `src/engine/filters/mod.rs` (1) |
| `engine/filters_composite.py` | 163 | 5 | 5 | 0 | 0 | 0 | `src/engine/filters/mod.rs` (1), `src/engine/filters/composite.rs` (1) |
| `engine/filters_geometry.py` | 843 | 30 | 30 | 0 | 0 | 0 | `src/engine/filters/geometry.rs` (1), `src/engine/filters/mod.rs` (1) |
| `engine/filters_hex.py` | 869 | 43 | 43 | 0 | 0 | 0 | `src/engine/filters/hex.rs` (1), `src/engine/filters/mod.rs` (1) |
| `engine/filters_units.py` | 584 | 36 | 35 | 0 | 1 | 0 | `src/engine/filters/nebkher.rs` (1), `src/engine/filters/gydion.rs` (1), `src/engine/filters/units.rs` (1) |
| `engine/handler.py` | 248 | 9 | 9 | 0 | 0 | 0 | `src/engine/mod.rs` (1) |
| `engine/hero_pieces.py` | 45 | 3 | 3 | 0 | 0 | 0 | - |
| `engine/map_loader.py` | 276 | 2 | 2 | 0 | 0 | 0 | `src/domain/board.rs` (1) |
| `engine/map_logic.py` | 207 | 6 | 5 | 0 | 0 | 1 | `src/engine/end_phase.rs` (1) |
| `engine/overrides.py` | 820 | 48 | 48 | 0 | 0 | 0 | `src/engine/overrides.rs` (1) |
| `engine/persistence.py` | 181 | 6 | 0 | 0 | 5 | 1 | - |
| `engine/phases.py` | 533 | 15 | 15 | 0 | 0 | 0 | `src/engine/phases.rs` (1) |
| `engine/probe.py` | 114 | 4 | 4 | 0 | 0 | 0 | `src/engine/probe.rs` (1) |
| `engine/rules.py` | 657 | 18 | 17 | 0 | 0 | 1 | `src/engine/rules.rs` (2), `src/engine/active.rs` (1), `src/engine/combat.rs` (1) |
| `engine/session.py` | 437 | 19 | 18 | 0 | 1 | 0 | `src/engine/context.rs` (1), `src/engine/mod.rs` (1), `src/engine/session.rs` (1) |
| `engine/setup.py` | 365 | 7 | 7 | 0 | 0 | 0 | `src/domain/state.rs` (1), `src/engine/snapshot.rs` (1) |
| `engine/starting_positions.py` | 193 | 12 | 12 | 0 | 0 | 0 | `src/engine/starting_positions.rs` (1) |
| `engine/stats.py` | 492 | 11 | 10 | 0 | 0 | 1 | `src/engine/active.rs` (2), `src/effects/mod.rs` (1), `src/engine/combat.rs` (1) |
| `engine/step_types.py` | 221 | 7 | 0 | 0 | 7 | 0 | - |
| `engine/steps/__init__.py` | 164 | 0 | 0 | 0 | 0 | 0 | - |
| `engine/steps/base.py` | 136 | 6 | 6 | 0 | 0 | 0 | `src/engine/mod.rs` (1) |
| `engine/steps/cards.py` | 2681 | 72 | 66 | 0 | 6 | 0 | `src/engine/steps/cards.rs` (2), `src/engine/steps/mod.rs` (1), `src/engine/rules.rs` (1) |
| `engine/steps/combat.py` | 2318 | 56 | 54 | 0 | 0 | 2 | `src/engine/combat.rs` (2), `src/engine/steps/spells.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/effects.py` | 863 | 22 | 17 | 0 | 0 | 5 | `src/engine/active.rs` (2), `src/engine/steps/passives.rs` (2), `src/engine/steps/mod.rs` (1) |
| `engine/steps/markers.py` | 1136 | 30 | 30 | 0 | 0 | 0 | `src/engine/steps/markers.rs` (2), `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/movement.py` | 1982 | 39 | 39 | 0 | 0 | 0 | `src/engine/steps/movement.rs` (2), `src/engine/steps/mod.rs` (1), `src/engine/context.rs` (1) |
| `engine/steps/phases.py` | 422 | 19 | 19 | 0 | 0 | 0 | `src/engine/context.rs` (1), `src/engine/steps/phases.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/pieces.py` | 555 | 19 | 19 | 0 | 0 | 0 | `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1), `src/engine/steps/pieces.rs` (1) |
| `engine/steps/reactions.py` | 440 | 8 | 8 | 0 | 0 | 0 | `src/engine/combat.rs` (1), `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/selection.py` | 1258 | 28 | 26 | 0 | 0 | 2 | `src/engine/steps/selection.rs` (2), `src/engine/end_phase.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/steps/spells.py` | 328 | 14 | 14 | 0 | 0 | 0 | `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1), `src/engine/steps/spells.rs` (1) |
| `engine/steps/utility.py` | 1087 | 52 | 52 | 0 | 0 | 0 | `src/engine/steps/utility.rs` (2), `src/engine/context.rs` (1), `src/engine/steps/mod.rs` (1) |
| `engine/topology.py` | 564 | 23 | 23 | 0 | 0 | 0 | `src/engine/active.rs` (1), `src/engine/topology.rs` (1) |
| `engine/validation.py` | 28 | 1 | 1 | 0 | 0 | 0 | - |
| `engine/validation_actions.py` | 254 | 4 | 4 | 0 | 0 | 0 | `src/engine/rules.rs` (2), `src/engine/steps/utility.rs` (1) |
| `engine/validation_displacement.py` | 214 | 6 | 6 | 0 | 0 | 0 | `src/engine/rules.rs` (1) |
| `engine/validation_effects.py` | 205 | 10 | 10 | 0 | 0 | 0 | `src/engine/active.rs` (2) |
| `engine/validation_movement.py` | 90 | 2 | 2 | 0 | 0 | 0 | `src/engine/rules.rs` (1) |
| `engine/validation_targeting.py` | 74 | 2 | 2 | 0 | 0 | 0 | `src/engine/active.rs` (1) |
| `engine/validation_terrain.py` | 238 | 5 | 5 | 0 | 0 | 0 | - |
| `engine/validation_types.py` | 55 | 4 | 4 | 0 | 0 | 0 | - |
| `main.py` | 18 | 0 | 0 | 0 | 0 | 0 | - |
| `scripts/arien_effects.py` | 738 | 0 | 0 | 0 | 0 | 0 | `src/effects/arien.rs` (1) |
| `scripts/bain_effects.py` | 835 | 7 | 7 | 0 | 0 | 0 | `src/effects/bain.rs` (1) |
| `scripts/brogan_effects.py` | 900 | 0 | 0 | 0 | 0 | 0 | `src/effects/brogan.rs` (1) |
| `scripts/brynn_effects.py` | 703 | 18 | 18 | 0 | 0 | 0 | `src/effects/brynn.rs` (1) |
| `scripts/check_card_items.py` | 75 | 3 | 1 | 0 | 2 | 0 | - |
| `scripts/cordelia_effects.py` | 771 | 13 | 6 | 0 | 7 | 0 | - |
| `scripts/cutter_effects.py` | 744 | 13 | 13 | 0 | 0 | 0 | `src/effects/cutter.rs` (1) |
| `scripts/demo_step_engine.py` | 66 | 1 | 0 | 0 | 1 | 0 | - |
| `scripts/dodger_effects.py` | 954 | 12 | 12 | 0 | 0 | 0 | `src/effects/dodger.rs` (1), `src/engine/filters/hex.rs` (1) |
| `scripts/emmitt_effects.py` | 828 | 6 | 6 | 0 | 0 | 0 | `src/effects/emmitt.rs` (1), `src/engine/context.rs` (1) |
| `scripts/garrus_effects.py` | 665 | 10 | 10 | 0 | 0 | 0 | `src/effects/garrus.rs` (1) |
| `scripts/gydion_effects.py` | 883 | 3 | 3 | 0 | 0 | 0 | `src/effects/gydion.rs` (1), `src/engine/context.rs` (1) |
| `scripts/hanu_effects.py` | 612 | 15 | 15 | 0 | 0 | 0 | `src/effects/hanu.rs` (1), `src/engine/context.rs` (1) |
| `scripts/ignatia_effects.py` | 949 | 32 | 32 | 0 | 0 | 0 | `src/effects/ignatia.rs` (1) |
| `scripts/migrate_shares.py` | 66 | 1 | 1 | 0 | 0 | 0 | - |
| `scripts/min_effects.py` | 924 | 4 | 4 | 0 | 0 | 0 | `src/effects/min.rs` (1), `src/engine/context.rs` (1) |
| `scripts/misa_effects.py` | 723 | 11 | 11 | 0 | 0 | 0 | `src/effects/misa.rs` (1) |
| `scripts/mortimer_effects.py` | 1091 | 18 | 18 | 0 | 0 | 0 | `src/effects/mortimer.rs` (1) |
| `scripts/mrak_effects.py` | 524 | 11 | 11 | 0 | 0 | 0 | `src/effects/mrak.rs` (1) |
| `scripts/nebkher_effects.py` | 884 | 2 | 2 | 0 | 0 | 0 | `src/effects/nebkher.rs` (1), `src/engine/context.rs` (1) |
| `scripts/playtest.py` | 1324 | 43 | 7 | 0 | 36 | 0 | - |
| `scripts/razzle_effects.py` | 614 | 13 | 13 | 0 | 0 | 0 | `src/effects/razzle.rs` (1), `src/engine/context.rs` (1) |
| `scripts/replay.py` | 73 | 1 | 1 | 0 | 0 | 0 | - |
| `scripts/rogue_effects.py` | 108 | 0 | 0 | 0 | 0 | 0 | - |
| `scripts/rowenna_effects.py` | 1073 | 3 | 3 | 0 | 0 | 0 | `src/effects/rowenna.rs` (1) |
| `scripts/sabina_effects.py` | 841 | 3 | 3 | 0 | 0 | 0 | `src/effects/sabina.rs` (1) |
| `scripts/silverarrow_effects.py` | 740 | 8 | 8 | 0 | 0 | 0 | `src/effects/silverarrow.rs` (1) |
| `scripts/snorri_effects.py` | 904 | 19 | 19 | 0 | 0 | 0 | `src/effects/snorri.rs` (1), `src/engine/context.rs` (1) |
| `scripts/swift_effects.py` | 693 | 15 | 15 | 0 | 0 | 0 | `src/effects/swift.rs` (1) |
| `scripts/takahide_effects.py` | 726 | 16 | 16 | 0 | 0 | 0 | `src/effects/takahide.rs` (1) |
| `scripts/tali_effects.py` | 717 | 13 | 13 | 0 | 0 | 0 | `src/effects/tali.rs` (1), `src/engine/context.rs` (1) |
| `scripts/tigerclaw_effects.py` | 1111 | 0 | 0 | 0 | 0 | 0 | `src/effects/tigerclaw.rs` (1) |
| `scripts/trinkets_effects.py` | 722 | 13 | 13 | 0 | 0 | 0 | `src/effects/trinkets.rs` (1), `src/engine/context.rs` (1) |
| `scripts/ursafar_effects.py` | 1182 | 3 | 3 | 0 | 0 | 0 | `src/effects/ursafar.rs` (1), `src/engine/rules.rs` (1) |
| `scripts/wasp_effects.py` | 898 | 0 | 0 | 0 | 0 | 0 | `src/effects/wasp.rs` (1) |
| `scripts/whisper_effects.py` | 1418 | 0 | 0 | 0 | 0 | 0 | `src/effects/whisper.rs` (1) |
| `scripts/widget_effects.py` | 667 | 11 | 11 | 0 | 0 | 0 | `src/effects/widget.rs` (1) |
| `scripts/wuk_effects.py` | 805 | 16 | 16 | 0 | 0 | 0 | `src/effects/wuk.rs` (1) |
| `scripts/xargatha_effects.py` | 731 | 0 | 0 | 0 | 0 | 0 | `src/effects/xargatha.rs` (1) |
| `server/__init__.py` | 1 | 0 | 0 | 0 | 0 | 0 | - |
| `server/admin.py` | 54 | 4 | 4 | 0 | 0 | 0 | `server/src/config.rs` (1) |
| `server/app.py` | 231 | 6 | 6 | 0 | 0 | 0 | - |
| `server/auth.py` | 52 | 3 | 1 | 0 | 2 | 0 | - |
| `server/bot_factory.py` | 263 | 7 | 1 | 0 | 6 | 0 | - |
| `server/bot_models.py` | 129 | 6 | 6 | 0 | 0 | 0 | - |
| `server/bots.py` | 1208 | 25 | 3 | 0 | 22 | 0 | `server/src/live/bot_side.rs` (1) |
| `server/bounded_compute.py` | 384 | 13 | 0 | 0 | 13 | 0 | - |
| `server/bug_reports.py` | 195 | 13 | 12 | 0 | 1 | 0 | `server/src/bugs.rs` (1) |
| `server/draft_registry.py` | 79 | 6 | 6 | 0 | 0 | 0 | `server/src/draft_registry.rs` (1) |
| `server/draft_ws.py` | 144 | 5 | 5 | 0 | 0 | 0 | `server/src/draft_ws.rs` (1) |
| `server/errors.py` | 104 | 8 | 8 | 0 | 0 | 0 | `src/engine/session.rs` (1) |
| `server/game_logger.py` | 299 | 21 | 20 | 0 | 1 | 0 | - |
| `server/map_paths.py` | 26 | 3 | 3 | 0 | 0 | 0 | - |
| `server/models.py` | 271 | 35 | 35 | 0 | 0 | 0 | - |
| `server/overrides.py` | 191 | 12 | 12 | 0 | 0 | 0 | `server/src/overrides.rs` (1) |
| `server/player_names.py` | 32 | 1 | 1 | 0 | 0 | 0 | - |
| `server/rate_limit.py` | 108 | 9 | 9 | 0 | 0 | 0 | `server/src/rate_limit.rs` (1) |
| `server/registry.py` | 473 | 20 | 20 | 0 | 0 | 0 | - |
| `server/replay.py` | 868 | 35 | 35 | 0 | 0 | 0 | `src/engine/replay.rs` (1) |
| `server/result_logging.py` | 25 | 1 | 1 | 0 | 0 | 0 | `server/src/textlog.rs` (1) |
| `server/routes_bug_reports.py` | 80 | 4 | 4 | 0 | 0 | 0 | `server/src/live.rs` (1), `server/src/rest_bugs.rs` (1) |
| `server/routes_draft.py` | 381 | 22 | 22 | 0 | 0 | 0 | `server/src/registry.rs` (1), `server/src/rest_draft.rs` (1) |
| `server/routes_games.py` | 612 | 15 | 4 | 11 | 0 | 0 | `server/src/rest_replay.rs` (1) |
| `server/routes_heroes.py` | 20 | 2 | 2 | 0 | 0 | 0 | - |
| `server/routes_overrides.py` | 137 | 4 | 4 | 0 | 0 | 0 | `server/src/history.rs` (1) |
| `server/routes_replays.py` | 231 | 8 | 8 | 0 | 0 | 0 | `server/src/replays.rs` (1), `server/src/rest_replay.rs` (1) |
| `server/routes_shares.py` | 134 | 5 | 5 | 0 | 0 | 0 | `server/src/rest_replay.rs` (1) |
| `server/share_bake.py` | 101 | 1 | 1 | 0 | 0 | 0 | `server/src/shares.rs` (1) |
| `server/share_mint.py` | 130 | 6 | 6 | 0 | 0 | 0 | `server/src/shares.rs` (1) |
| `server/shares.py` | 581 | 25 | 23 | 0 | 2 | 0 | `server/src/shares.rs` (1) |
| `server/time_control.py` | 844 | 28 | 27 | 1 | 0 | 0 | `src/engine/clock/timed.rs` (1), `src/engine/clock.rs` (1) |
| `server/visibility.py` | 269 | 9 | 9 | 0 | 0 | 0 | `src/domain/visibility.rs` (1) |
| `server/workers.py` | 121 | 7 | 0 | 0 | 7 | 0 | - |
| `server/ws.py` | 1280 | 26 | 26 | 0 | 0 | 0 | `src/engine/session.rs` (2), `server/src/live.rs` (1) |

Total: a=1652, b=12, c=167, d=23.

#### Falta portar (b) e morto (d), por módulo

**`domain/hex.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `parse_hex_key` | 24 | 9 | d | nenhuma referência em `src/` |

**`domain/input.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `InputResponse.from_legacy` | 335 | 26 | d | nenhum chamador |

**`domain/models/unit.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `Hero.get_effective_initiative` | 113 | 11 | d | nenhuma referência em `src/` |
| `Hero.return_card_to_deck` | 304 | 10 | d | nenhum chamador (a Takahide cita o nome só em comentário) |
| `Hero.initialize_state` | 315 | 20 | d | nenhuma referência em `src/` |

**`domain/state.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `GameState.get_markers_on_hero` | 257 | 3 | d | nenhuma referência em `src/` |
| `GameState.awaiting_input_type` | 537 | 8 | d | nenhum chamador |

**`engine/effect_manager.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `EffectManager.deactivate_effects_by_card` | 364 | 8 | d | nenhum chamador (só comentário) |
| `EffectManager.activate_effect_by_id` | 374 | 6 | d | nenhum chamador (só comentário) |
| `EffectManager.deactivate_effect_by_id` | 382 | 6 | d | nenhum chamador (só comentário) |

**`engine/map_logic.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `count_enemies` | 116 | 24 | d | nenhuma referência em `src/` |

**`engine/persistence.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `load_all_games` | 156 | 16 | d | nenhuma referência em `src/` |

**`engine/rules.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `validate_attack_target` | 435 | 43 | d | nenhuma referência em `src/` |

**`engine/stats.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `_count_matching_units` | 330 | 4 | d | nenhuma referência em `src/` |

**`engine/steps/combat.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `RespawnMinionStep` | 1123 | 69 | d | ninguém monta o passo (o jogo usa `RespawnMinionAtHexStep`) |
| `RespawnMinionStep.resolve` | 1133 | 59 | d | ninguém monta o passo |

**`engine/steps/effects.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `CancelEffectsStep` | 453 | 105 | d | só o exemplo da docstring monta o passo |
| `CancelEffectsStep.resolve` | 474 | 46 | d | só o exemplo da docstring monta o passo |
| `CancelEffectsStep._get_effect_origin` | 521 | 5 | d | só o exemplo da docstring monta o passo |
| `CancelEffectsStep._get_scope_origin` | 527 | 8 | d | só o exemplo da docstring monta o passo |
| `CancelEffectsStep._get_zone_for_hex` | 553 | 5 | d | só o exemplo da docstring monta o passo |

**`engine/steps/selection.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `AskConfirmationStep` | 746 | 36 | d | só um teste do Python monta o passo |
| `AskConfirmationStep.resolve` | 757 | 25 | d | só um teste do Python monta o passo |

**`server/routes_games.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `_result_to_response` | 73 | 13 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `set_ready` | 168 | 44 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `get_game_view` | 251 | 18 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `commit_card` | 272 | 53 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `uncommit_card` | 328 | 46 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `pass_turn` | 377 | 32 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `planning_done` | 412 | 32 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `submit_input` | 447 | 50 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `advance` | 500 | 16 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `rollback_action` | 519 | 35 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |
| `give_gold_cheat` | 557 | 56 | b | rota REST de jogada sem par no Rust (decisão de 08/12, `servidor-rust.md`: o frontend `master` joga só por WebSocket); o guia `docs/CLIENT_INTEGRATION_GUIDE.md` do Python as documenta |

**`server/time_control.py`**

| Símbolo | Linha | Linhas | Classe | Nota |
|---|---|---|---|---|
| `timed_rest_mutation` | 685 | 39 | b | relógio nas rotas REST de jogada, sem par (ver a tabela de rotas) |

### `not_ported!` no Rust

33 pontos que ainda abortam a partida (o `not_ported!` é o que falta portar; o servidor isola a partida).

| Local | Mensagem |
|---|---|
| `src/effects/mod.rs:419` | "aura de valor com filtro de contagem sem tradução" |
| `src/effects/mod.rs:529` | "efeito {id}: build_steps" |
| `src/effects/mod.rs:570` | "efeito {id}: build_defense_steps" |
| `src/effects/mod.rs:579` | "efeito {id}: build_on_block_steps" |
| `src/effects/mod.rs:593` | "efeito {id}: should_offer_passive" |
| `src/effects/mod.rs:602` | "efeito {id}: on_ultimate_unlocked" |
| `src/effects/mod.rs:617` | "efeito {id}: get_passive_steps" |
| `src/effects/mod.rs:686` | "efeito {id}: get_action_prevention_reason" |
| `src/effects/trinkets.rs:38` | "carta da Trinkets sem a Trinkets na partida" |
| `src/engine/active.rs:959` | "CreateEffectStep sem ator (source_id \"system\")" |
| `src/engine/combat.rs:96` | "bônus de ataque com {v:?}" |
| `src/engine/end_phase.rs:559` | "ResolveDisplacementStep de não lacaio" |
| `src/engine/end_phase.rs:931` | "UPGRADE_PHASE sem opções (todo herói pendente só com nível III)" |
| `src/engine/end_phase.rs:1182` | "RespawnMinionAtHexStep de quem não é herói" |
| `src/engine/filters/mod.rs:423` | "chave de contexto {k} com valor {v:?} no lugar de entidade" |
| `src/engine/filters/mod.rs:508` | "viagem rápida de quem não é herói" |
| `src/engine/rules.rs:234` | "BASIC_ACTION_STAT_BONUS (performing_card)" |
| `src/engine/steps/cards.rs:499` | "limpar sem quem age no tabuleiro" |
| `src/engine/steps/cards.rs:1455` | (próxima linha) |
| `src/engine/steps/markers.rs:143` | "PlaceTokenStep para fora do tabuleiro" |
| `src/engine/steps/markers.rs:206` | "ficha de quem não é herói" |
| `src/engine/steps/markers.rs:262` | "MoveTokenStep para fora do tabuleiro" |
| `src/engine/steps/markers.rs:415` | "PlaceMarkerStep sem quem age (\"system\")" |
| `src/engine/steps/markers.rs:985` | "PlaceTurretStep sem a Trinkets na partida" |
| `src/engine/steps/movement.rs:187` | "chave {k} com {v:?} no lugar de casa" |
| `src/engine/steps/movement.rs:195` | "deslocamento sem quem age (\"system\")" |
| `src/engine/steps/movement.rs:255` | "MoveUnitStep para fora do tabuleiro" |
| `src/engine/steps/movement.rs:480` | "MinePathChoiceStep sem ator" |
| `src/engine/steps/movement.rs:705` | "distância de empurrão {v:?}" |
| `src/engine/steps/selection.rs:382` | "SelectStep sem herói agindo" |
| `src/engine/steps/selection.rs:589` | "MultiSelectStep de {:?}" |
| `src/engine/steps/selection.rs:659` | "MultiSelectStep de quem não é herói" |
| `src/engine/steps/utility.rs:605` | "MayRepeatOnceStep de quem não é herói" |

### Versões de regra do Python

O Python carrega a versão de regra no log (`rules_version`) e mantém o caminho de cada versão antiga; o Rust só joga a `12` (`ReplayError::Rules` para as outras). Um log gravado em versão menor não abre no Rust.

| Porta | Versão | O que muda (comentário do Python) | Onde é lida |
|---|---|---|---|
| `REPERFORM_OFFERS_REPLACEMENT` | 1 | Fast Travel / Clear may replace a re-performed primary | `engine/steps/cards.py:1772`, `engine/steps/cards.py:1930` |
| `ATTACK_IMMUNITY_COVERS_WHOLE_ACTION` | 2 | Attack immunity covers every effect of the attack | `engine/effect_manager.py:129`, `engine/filters_units.py:323`, `engine/rules.py:327` |
| `HURRY_UP_INITIATIVE_OVERRIDE` | 3 | Hurry Up! overrides Initiative only while the card is unresolved | `engine/steps/cards.py:95`, `engine/steps/cards.py:121` |
| `TARGET_DEFEAT_LOG` | 4 | "if the target is (not) defeated" reads the defeat log, not block_succeeded | `scripts/hanu_effects.py:506`, `scripts/tali_effects.py:603`, `scripts/tali_effects.py:654`, `scripts/ursafar_effects.py:560` |
| `EMPTY_MEANS_NOT_OBSTACLE` | 5 | a space that counts as an obstacle for the performer is not empty | `scripts/dodger_effects.py:102` |
| `TOKENS_CANNOT_CROSS_MINES` | 6 | mines are passable only for units, not a moved token like Pyro | `engine/validation_terrain.py:183` |
| `THIS_TURN_OUTLASTS_END_OF_TURN` | 7 | "this turn" effects apply during end-of-turn triggers | `engine/phases.py:487` |
| `SIGILS_BIRD_SINGLE_TARGET_PROMPT` | 8 | Rune Sigils' bird offers adjacent units and minions together | `scripts/snorri_effects.py:814` |
| `ROLLING_STONE_SKIPS_DENIED_SPACES` | 9 | Rolling Stone's budget skips spaces that count as obstacles | `engine/filters_geometry.py:470` |
| `SHARED_ACTION_LIFECYCLE` | 10 | forced moves and hand-built repeats are full actions | `engine/steps/movement.py:1873`, `engine/steps/utility.py:398`, `scripts/bain_effects.py:532`, `scripts/bain_effects.py:670` (+5) |
| `TOKENS_BLOCK_HERO_RESPAWN` | 11 | a token blocks hero respawn; only minions clear it | `engine/steps/combat.py:1031` |
| `CHARGE_ANCHOR_IS_TARGETABLE` | 12 |  | `engine/filters_composite.py:141`, `engine/filters_composite.py:154` |

<!-- varredura:fim -->

<!-- cobertura:inicio -->
### Cobertura das linhas de regra (`coverage.py`)

Linhas de regra (comandos executáveis em `engine/`, `domain/`, `scripts/` dos heróis, `server/` e `draft/`): **23109**. Executadas por alguma gravação: **20105** (87.0%). Não executadas: **3004**.

| Classe | Linhas | O que é |
|---|---|---|
| 1 | 1135 | regra alcançável que nunca foi exercitada (precisa de partida ou teste novo) |
| 1? | 0 | candidata a 1, sem veredito ainda |
| 2 | 54 | beta (Cordelia) |
| 3 | 1549 | defesa ou código morto |
| 4 | 266 | só de ferramenta ou de IA |

Por área:

| Área | Linhas | Não executadas | % |
|---|---|---|---|
| `domain/` | 2378 | 196 | 8.2 |
| `draft/` | 311 | 5 | 1.6 |
| `engine/` | 10913 | 1530 | 14.0 |
| `scripts/` | 4571 | 132 | 2.9 |
| `server/` | 4936 | 1141 | 23.1 |

Por módulo (só os com linha não executada):

| Módulo | Linhas | Executadas | 1 | 1? | 2 | 3 | 4 |
|---|---|---|---|---|---|---|---|
| `engine/steps/cards.py` | 1252 | 1028 | 36 | 0 | 34 | 154 | 0 |
| `server/routes_games.py` | 293 | 87 | 112 | 0 | 0 | 94 | 0 |
| `engine/steps/combat.py` | 1045 | 852 | 40 | 0 | 0 | 153 | 0 |
| `server/replay.py` | 385 | 225 | 116 | 0 | 0 | 44 | 0 |
| `server/bots.py` | 448 | 298 | 0 | 0 | 0 | 0 | 150 |
| `server/registry.py` | 281 | 138 | 108 | 0 | 0 | 35 | 0 |
| `engine/steps/movement.py` | 897 | 756 | 57 | 0 | 0 | 84 | 0 |
| `engine/filters_geometry.py` | 474 | 390 | 21 | 0 | 0 | 63 | 0 |
| `engine/steps/effects.py` | 365 | 281 | 9 | 0 | 0 | 75 | 0 |
| `server/ws.py` | 707 | 625 | 64 | 0 | 0 | 18 | 0 |
| `server/time_control.py` | 444 | 371 | 44 | 0 | 0 | 29 | 0 |
| `engine/steps/utility.py` | 591 | 519 | 19 | 0 | 0 | 53 | 0 |
| `server/shares.py` | 286 | 217 | 19 | 0 | 0 | 50 | 0 |
| `engine/filters_hex.py` | 488 | 425 | 22 | 0 | 0 | 41 | 0 |
| `engine/rules.py` | 325 | 269 | 22 | 0 | 0 | 34 | 0 |
| `engine/steps/markers.py` | 476 | 421 | 15 | 0 | 0 | 40 | 0 |
| `engine/steps/selection.py` | 608 | 559 | 15 | 0 | 0 | 34 | 0 |
| `engine/filters_units.py` | 319 | 274 | 2 | 0 | 0 | 28 | 15 |
| `engine/persistence.py` | 73 | 34 | 24 | 0 | 0 | 15 | 0 |
| `engine/phases.py` | 266 | 227 | 10 | 0 | 0 | 29 | 0 |
| `engine/session.py` | 200 | 161 | 20 | 0 | 0 | 19 | 0 |
| `engine/steps/pieces.py` | 297 | 259 | 18 | 0 | 0 | 20 | 0 |
| `domain/input.py` | 165 | 129 | 13 | 0 | 0 | 23 | 0 |
| `domain/models/unit.py` | 189 | 154 | 7 | 0 | 0 | 28 | 0 |
| `domain/state.py` | 386 | 351 | 18 | 0 | 0 | 17 | 0 |
| `server/bounded_compute.py` | 167 | 132 | 0 | 0 | 0 | 0 | 35 |
| `server/bot_factory.py` | 113 | 79 | 0 | 0 | 0 | 0 | 34 |
| `server/app.py` | 143 | 113 | 20 | 0 | 0 | 10 | 0 |
| `engine/stats.py` | 243 | 214 | 15 | 0 | 0 | 14 | 0 |
| `engine/validation_effects.py` | 102 | 77 | 8 | 0 | 0 | 17 | 0 |
| `server/bug_reports.py` | 113 | 88 | 6 | 0 | 0 | 19 | 0 |
| `engine/validation_actions.py` | 124 | 100 | 19 | 0 | 0 | 5 | 0 |
| `engine/map_logic.py` | 107 | 84 | 2 | 0 | 0 | 21 | 0 |
| `server/game_logger.py` | 144 | 121 | 11 | 0 | 0 | 12 | 0 |
| `domain/hex.py` | 143 | 121 | 12 | 0 | 0 | 10 | 0 |
| `engine/effect_manager.py` | 173 | 152 | 3 | 0 | 0 | 18 | 0 |
| `scripts/cordelia_effects.py` | 153 | 133 | 0 | 0 | 20 | 0 | 0 |
| `domain/models/card.py` | 179 | 161 | 6 | 0 | 0 | 12 | 0 |
| `engine/steps/spells.py` | 152 | 134 | 10 | 0 | 0 | 8 | 0 |
| `engine/topology.py` | 141 | 123 | 14 | 0 | 0 | 4 | 0 |
| `engine/handler.py` | 132 | 116 | 9 | 0 | 0 | 7 | 0 |
| `server/routes_replays.py` | 104 | 88 | 11 | 0 | 0 | 5 | 0 |
| `engine/overrides.py` | 340 | 325 | 10 | 0 | 0 | 5 | 0 |
| `engine/validation_terrain.py` | 121 | 106 | 4 | 0 | 0 | 11 | 0 |
| `server/draft_ws.py` | 84 | 70 | 11 | 0 | 0 | 3 | 0 |
| `domain/card_knowledge.py` | 129 | 116 | 0 | 0 | 0 | 0 | 13 |
| `engine/map_loader.py` | 178 | 165 | 4 | 0 | 0 | 9 | 0 |
| `engine/steps/reactions.py` | 181 | 168 | 1 | 0 | 0 | 12 | 0 |
| `server/routes_overrides.py` | 68 | 55 | 11 | 0 | 0 | 2 | 0 |
| `engine/filters_cards.py` | 86 | 74 | 2 | 0 | 0 | 10 | 0 |
| `scripts/dodger_effects.py` | 204 | 192 | 1 | 0 | 0 | 11 | 0 |
| `server/workers.py` | 47 | 35 | 0 | 0 | 0 | 0 | 12 |
| `scripts/tali_effects.py` | 155 | 144 | 6 | 0 | 0 | 5 | 0 |
| `scripts/tigerclaw_effects.py` | 143 | 132 | 5 | 0 | 0 | 6 | 0 |
| `domain/board.py` | 77 | 67 | 7 | 0 | 0 | 3 | 0 |
| `server/rate_limit.py` | 68 | 58 | 8 | 0 | 0 | 2 | 0 |
| `domain/time_control.py` | 248 | 239 | 8 | 0 | 0 | 1 | 0 |
| `engine/validation_displacement.py` | 68 | 59 | 8 | 0 | 0 | 1 | 0 |
| `scripts/min_effects.py` | 170 | 161 | 3 | 0 | 0 | 6 | 0 |
| `server/admin.py` | 21 | 12 | 7 | 0 | 0 | 2 | 0 |
| `domain/views.py` | 172 | 164 | 5 | 0 | 0 | 3 | 0 |
| `engine/setup.py` | 138 | 130 | 3 | 0 | 0 | 5 | 0 |
| `engine/effects.py` | 149 | 142 | 3 | 0 | 0 | 4 | 0 |
| `engine/steps/phases.py` | 208 | 201 | 5 | 0 | 0 | 2 | 0 |
| `scripts/gydion_effects.py` | 173 | 166 | 1 | 0 | 0 | 6 | 0 |
| `scripts/rogue_effects.py` | 21 | 14 | 0 | 0 | 0 | 0 | 7 |
| `scripts/takahide_effects.py` | 163 | 156 | 4 | 0 | 0 | 3 | 0 |
| `engine/filters_base.py` | 33 | 27 | 4 | 0 | 0 | 2 | 0 |
| `engine/filters_composite.py` | 91 | 85 | 3 | 0 | 0 | 3 | 0 |
| `server/errors.py` | 48 | 42 | 0 | 0 | 0 | 6 | 0 |
| `engine/starting_positions.py` | 113 | 108 | 0 | 0 | 0 | 5 | 0 |
| `engine/validation_targeting.py` | 30 | 25 | 2 | 0 | 0 | 3 | 0 |
| `scripts/ignatia_effects.py` | 247 | 242 | 2 | 0 | 0 | 3 | 0 |
| `scripts/snorri_effects.py` | 223 | 218 | 3 | 0 | 0 | 2 | 0 |
| `server/overrides.py` | 99 | 94 | 1 | 0 | 0 | 4 | 0 |
| `server/routes_shares.py` | 48 | 43 | 3 | 0 | 0 | 2 | 0 |
| `server/share_mint.py` | 70 | 65 | 2 | 0 | 0 | 3 | 0 |
| `domain/models/spell.py` | 41 | 37 | 1 | 0 | 0 | 3 | 0 |
| `engine/step_types.py` | 98 | 94 | 1 | 0 | 0 | 3 | 0 |
| `engine/validation_movement.py` | 35 | 31 | 3 | 0 | 0 | 1 | 0 |
| `scripts/sabina_effects.py` | 105 | 101 | 0 | 0 | 0 | 4 | 0 |
| `scripts/ursafar_effects.py` | 171 | 167 | 0 | 0 | 0 | 4 | 0 |
| `server/routes_bug_reports.py` | 39 | 35 | 4 | 0 | 0 | 0 | 0 |
| `domain/factory.py` | 17 | 14 | 0 | 0 | 0 | 3 | 0 |
| `draft/service.py` | 156 | 153 | 1 | 0 | 0 | 2 | 0 |
| `engine/steps/base.py` | 61 | 58 | 1 | 0 | 0 | 2 | 0 |
| `scripts/bain_effects.py` | 132 | 129 | 0 | 0 | 0 | 3 | 0 |
| `scripts/garrus_effects.py` | 112 | 109 | 0 | 0 | 0 | 3 | 0 |
| `scripts/wasp_effects.py` | 120 | 117 | 1 | 0 | 0 | 2 | 0 |
| `server/visibility.py` | 139 | 136 | 2 | 0 | 0 | 1 | 0 |
| `domain/models/spawn.py` | 22 | 20 | 0 | 0 | 0 | 2 | 0 |
| `draft/modes.py` | 86 | 84 | 0 | 0 | 0 | 2 | 0 |
| `engine/hero_pieces.py` | 21 | 19 | 1 | 0 | 0 | 1 | 0 |
| `scripts/cutter_effects.py` | 116 | 114 | 0 | 0 | 0 | 2 | 0 |
| `scripts/hanu_effects.py` | 114 | 112 | 1 | 0 | 0 | 1 | 0 |
| `scripts/nebkher_effects.py` | 128 | 126 | 0 | 0 | 0 | 2 | 0 |
| `scripts/silverarrow_effects.py` | 110 | 108 | 1 | 0 | 0 | 1 | 0 |
| `scripts/swift_effects.py` | 128 | 126 | 0 | 0 | 0 | 2 | 0 |
| `scripts/widget_effects.py` | 127 | 125 | 0 | 0 | 0 | 2 | 0 |
| `server/draft_registry.py` | 55 | 53 | 1 | 0 | 0 | 1 | 0 |
| `server/share_bake.py` | 25 | 23 | 2 | 0 | 0 | 0 | 0 |
| `domain/models/marker.py` | 37 | 36 | 1 | 0 | 0 | 0 | 0 |
| `engine/probe.py` | 57 | 56 | 0 | 0 | 0 | 1 | 0 |
| `scripts/arien_effects.py` | 86 | 85 | 0 | 0 | 0 | 1 | 0 |
| `scripts/brogan_effects.py` | 85 | 84 | 0 | 0 | 0 | 1 | 0 |
| `scripts/emmitt_effects.py` | 159 | 158 | 0 | 0 | 0 | 1 | 0 |
| `scripts/misa_effects.py` | 109 | 108 | 0 | 0 | 0 | 1 | 0 |
| `scripts/mortimer_effects.py` | 194 | 193 | 0 | 0 | 0 | 1 | 0 |
| `scripts/razzle_effects.py` | 150 | 149 | 0 | 0 | 0 | 1 | 0 |
| `scripts/whisper_effects.py` | 106 | 105 | 0 | 0 | 0 | 1 | 0 |
| `scripts/wuk_effects.py` | 141 | 140 | 0 | 0 | 0 | 1 | 0 |
| `scripts/xargatha_effects.py` | 83 | 82 | 0 | 0 | 0 | 1 | 0 |
| `server/auth.py` | 28 | 27 | 0 | 0 | 0 | 1 | 0 |
| `server/bot_models.py` | 42 | 41 | 0 | 0 | 0 | 1 | 0 |
| `server/map_paths.py` | 14 | 13 | 0 | 0 | 0 | 1 | 0 |
| `server/player_names.py` | 13 | 12 | 0 | 0 | 0 | 1 | 0 |
| `server/routes_draft.py` | 207 | 206 | 0 | 0 | 0 | 1 | 0 |

#### Classe 1: regra alcançável nunca exercitada

325 funções, 1135 linhas (fora as linhas de defesa de cada uma, contadas na classe 3).

| Função | Não exec./total | Linhas | Nota |
|---|---|---|---|
| `server/replay.py::_apply_decision` | 25/51 | 758-759,763-768,771-772,774-776,785,788,794,796,798,803-805,810,814-815,817-822,824-825,82... | as decisões do log que a sonda não grava (`timer_timeout`, `ov_patch`, `ov_unstick`, `ov_rewind`) quando o log é refeito pelo replay. Alcançar: abrir `/replays/{id}/state` de uma partida com essas decisões |
| `server/routes_games.py::commit_card` | 24/32 | 278-280,282-287,289-291,293-295,297,300,302,307,309-310,315-324 | rota REST de jogada: sem par no Rust (decisão de 08/12: o frontend `master` só joga por WebSocket). Alcançar: chamar a rota com `curl`, como `tests/server/test_server_rest.py` do Python |
| `server/ws.py::_normalize_ping_target` | 23/52 | 117,125,138-139,141-143,145,150-158,160-167,169,171-173 | alvo de `POINTER` mal formado (hex fora do tabuleiro, unidade escondida). Alcançar: sonda de sala com `POINTER` torto |
| `server/routes_games.py::uncommit_card` | 22/27 | 337-339,341-346,352-358,363-364,366-373 | rota REST de jogada: sem par no Rust (decisão de 08/12: o frontend `master` só joga por WebSocket). Alcançar: chamar a rota com `curl`, como `tests/server/test_server_rest.py` do Python |
| `server/routes_games.py::submit_input` | 22/25 | 453-455,457-458,463,465-468,471,475,479-480,483-484,489-496 | rota REST de jogada: sem par no Rust (decisão de 08/12: o frontend `master` só joga por WebSocket). Alcançar: chamar a rota com `curl`, como `tests/server/test_server_rest.py` do Python |
| `server/routes_games.py::pass_turn` | 18/22 | 382-384,386-391,393-394,399-408 | rota REST de jogada: sem par no Rust (decisão de 08/12: o frontend `master` só joga por WebSocket). Alcançar: chamar a rota com `curl`, como `tests/server/test_server_rest.py` do Python |
| `server/registry.py::GameRegistry.unload_idle_finished_games` | 17/22 | 322-332,336-345 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `engine/validation_actions.py::ActionValidationMixin.can_repeat_action` | 16/26 | 224,234-248,254 | o `deny` por efeito que impede a repetição (linha 224) e o herói sem posição própria (234-254: a Razzle, `piece_supply > 0`, que age pelas peças). Alcançar: a Razzle numa carta que repete a ação; uma carta que repete com efeito de proibição ativo |
| `server/routes_games.py::planning_done` | 16/20 | 419-421,423-428,430-431,436-443 | rota REST de jogada: sem par no Rust (decisão de 08/12: o frontend `master` só joga por WebSocket). Alcançar: chamar a rota com `curl`, como `tests/server/test_server_rest.py` do Python |
| `server/time_control.py::timed_rest_mutation` | 15/20 | 697-703,705-707,709,713-715,717-718,720-721,723 | relógio nas rotas REST de jogada (idem `routes_games.py`) |
| `server/registry.py::GameRegistry.remove` | 14/16 | 203-216,218 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/registry.py::GameRegistry.cleanup_stale_games` | 14/17 | 394-395,397-399,401-406,411-412,415-416,418 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/replay.py::cleanup_old_replays` | 14/21 | 848-849,851-868 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `engine/persistence.py::load_game_payload` | 13/14 | 110-111,115-116,121-124,127-129,133,135 | save do estado em JSON, do Python (o Rust guarda o log, `servidor-rust.md` 5.2). caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `engine/steps/combat.py::CheckMinionProtectionStep.resolve` | 13/47 | 788,825,828-833,835,837-839,841,844,902-903,911 | a proteção de lacaio que sacrifica a ficha (`sacrifice_origin_token`, o Totem da Tali). Alcançar: Tali com o Totem na mesa e um ataque a lacaio aliado dentro do alcance |
| `engine/steps/movement.py::PushUnitStep.resolve` | 13/116 | 1206,1214-1215,1226,1237-1238,1241-1242,1253,1257,1260,1306-1307,1309,1356-1362,1366-1368 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `server/registry.py::GameRegistry._managed_from_save` | 13/18 | 284-300 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/registry.py::GameRegistry._load_unloaded` | 12/18 | 164,166-181 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/replay.py::_read_log_records` | 12/23 | 148-165 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/replay.py::ReplayRecorder.restore_from_save` | 12/16 | 200-201,206-218 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `engine/steps/movement.py::ForceDefenseCardMovementStep._build_primary_movement_steps` | 11/15 | 1964-1965,1967-1970,1972-1973,1976-1980,1982 | monta o movimento da carta de defesa forçada (a carta joga o movimento como ação principal). Alcançar: um efeito que force uma defesa e a carta jogada ser de movimento |
| `server/replay.py::load_clock_telemetry` | 11/14 | 412-414,416-425 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/replay.py::replay_game` | 11/14 | 497-498,500-502,505-507,510-512,514,516 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/ws.py::game_ws` | 11/225 | 921-923,991,1016,1020,1040-1041,1116,1154,1201-1202,1260,1266 | mensagem do cliente fora de ordem ou malformada, ou expiração de override. Alcançar: sonda de sala (`sala-dif-*`) com o caso |
| `domain/hex.py::Hex._round` | 10/11 | 248-251,253-256,258-259 | arredondamento do hex fracionário (linha de visão e alcance diagonal); o Rust refaz com inteiros. Alcançar: um filtro de linha reta ou de visão com ponto fracionário |
| `engine/session.py::GameSession.reapply_rollback_flag` | 10/16 | 338-352 | reaplica o desfazer depois de recarregar a partida do save; caminho do reinício do servidor |
| `server/registry.py::GameRegistry.restore_all` | 10/24 | 255,260-264,268-276,279 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/registry.py::GameRegistry._delete_unjoined_files` | 10/16 | 372-374,376-387 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/time_control.py::resume_timers` | 10/14 | 800-805,815-819 | retomada e prazo do relógio (`resume_timers`, prazo de planejamento). Alcançar: pausar e retomar a partida com relógio pelo override |
| `engine/topology.py::TopologyService.hex_in_scope` | 9/20 | 320,332-336,338,341-343,345 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `server/replay.py::verify_replay` | 9/24 | 534-535,549-550,563-565,569-570 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/routes_games.py::advance` | 9/11 | 505-507,509-515 | rota REST de jogada: sem par no Rust (decisão de 08/12: o frontend `master` só joga por WebSocket). Alcançar: chamar a rota com `curl`, como `tests/server/test_server_rest.py` do Python |
| `server/routes_overrides.py::_decision_label` | 9/34 | 70,72,74,82,85,87,93-94,97 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `domain/time_control.py::finish_game_clock` | 8/9 | 166-173 | para o relógio da partida no fim do jogo. Alcançar: partida com relógio que acaba por `GAME_OVER` (a sonda `--relogio` parou antes) |
| `engine/handler.py::_clear_to_pending_combat` | 8/25 | 154-155,160-163,167,169-172 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/rules.py::validate_movement_path` | 8/36 | 114,117,124-125,155,162-163,165,167-168,173-174 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/stats.py::get_computed_stat` | 8/95 | 169,229,239,261-265,279,286,323-325 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `server/draft_ws.py::broadcast_draft` | 8/21 | 62-63,66,69,73-74,76-78 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/ws.py::_handle_pass_turn` | 8/15 | 605-612 | mensagem do cliente fora de ordem ou malformada, ou expiração de override. Alcançar: sonda de sala (`sala-dif-*`) com o caso |
| `engine/steps/combat.py::RespawnMinionAtHexStep._resolve_lane_bound` | 7/49 | 1323,1334-1335,1340-1341,1345-1346,1365-1366,1373-1376 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/movement.py::ForceDefenseCardMovementStep.resolve` | 7/41 | 1822,1831,1840-1843,1845,1853-1854,1877,1879,1882-1883 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `server/registry.py::GameRegistry._cleanup_orphaned_logs` | 7/15 | 428-431,433-434,439-441 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `engine/rules.py::_entity_team` | 6/11 | 197-200,202-203 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/stats.py::_matches_affects_filter` | 6/31 | 96,102,124,130,135-136,138-139,141 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/steps/cards.py::CountCardsStep.resolve` | 6/28 | 1464-1465,1474-1475,1479-1480,1483,1486-1489,1491 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/combat.py::RespawnHeroStep.resolve` | 6/60 | 1007,1034,1051-1052,1072-1073,1078-1079,1084,1086-1088 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/pieces.py::RazzleMirroredPushStep.resolve` | 6/42 | 249,254,267,273,277,284-285 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `scripts/tali_effects.py::ReignOfWinterEffect.should_offer_passive` | 6/18 | 651,663-664,666-668,673-676 | ramo da carta que nenhuma partida de 1.200 + as fixtures exercitou. Alcançar: `tools/conferencia/gravar_cobertura.py <Herói>` com mais candidatas, ou uma mesa dirigida |
| `server/app.py::_cleanup_loop` | 6/13 | 70-75,78-80 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/app.py::create_app` | 6/39 | 191,196-200 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/replay.py::rebuild_session_for_rewind` | 6/8 | 646-652 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/routes_replays.py::_get_cursor` | 6/23 | 111-113,115-116,123 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/ws.py::_expire_override` | 6/16 | 823,829-835 | mensagem do cliente fora de ordem ou malformada, ou expiração de override. Alcançar: sonda de sala (`sala-dif-*`) com o caso |
| `domain/views.py::_build_card_reveal_view` | 5/11 | 480-483,495-496,498 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/session.py::GameSession._determine_winner` | 5/14 | 429-437 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/steps/movement.py::MinePathChoiceStep._get_moving_unit_id` | 5/8 | 647-651 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/utility.py::ComputeDistanceStep.resolve` | 5/29 | 306,310-311,314-315,322-323,325,328-329,332-333 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/utility.py::ApplyAfterAttackCardTextStep.resolve` | 5/45 | 1029,1038,1058,1071-1076 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `server/admin.py::require_admin` | 5/10 | 48-54 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/registry.py::GameRegistry.expire_unjoined_games` | 5/14 | 360-361,364-366,368 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/ws.py::_send_captured_broadcast` | 5/29 | 366-367,370-371,383-384 | mensagem do cliente fora de ordem ou malformada, ou expiração de override. Alcançar: sonda de sala (`sala-dif-*`) com o caso |
| `domain/input.py::InputRequest.get` | 4/5 | 205-208 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/state.py::GameState.active_zone_id` | 4/8 | 376-377,381,385-386,390 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/state.py::GameState.wave_counter` | 4/8 | 395-396,400,404-405,409 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/filters_geometry.py::MaxEmptySpacesInLineFilter.apply` | 4/27 | 447,451,453,455,459,463-464,469,475 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/map_loader.py::load_map` | 4/115 | 147,195-196,198,210,242,256,265-266,269,272 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/persistence.py::delete_game_save` | 4/7 | 176-181 | save do estado em JSON, do Python (o Rust guarda o log, `servidor-rust.md` 5.2). caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `engine/phases.py::uncommit_card` | 4/25 | 137,141,148,152-154,157 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/rules.py::find_reachable_hexes` | 4/34 | 33,57,68,80-81 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/session.py::GameSession.rollback` | 4/23 | 153,155-157,159,161-163 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/steps/cards.py::build_card_action_steps` | 4/32 | 2239-2243 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/combat.py::ReturnMinionToZoneStep.resolve` | 4/40 | 2055,2061,2105-2106,2123-2124 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/markers.py::PlaceTurretStep.resolve` | 4/26 | 796,800,807-808,812,814 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/movement.py::MoveUnitStep.resolve` | 4/93 | 71,77,84-85,97-98,110,117,127-130 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/movement.py::FastTravelStep.resolve` | 4/7 | 483-485,487-488,490 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/movement.py::ResolveDisplacementStep.resolve` | 4/65 | 1667,1680,1720,1740,1745-1746,1763-1764 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/selection.py::SelectStep.resolve` | 4/159 | 155,158,349,378,384-385,403 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/validation_effects.py::EffectValidationMixin._matches_affects_filter` | 4/34 | 139,145,177-180,182 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/validation_terrain.py::TerrainValidationMixin.is_passable_token` | 4/18 | 197-201 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `scripts/takahide_effects.py::ReadyForWarEffect.on_ultimate_unlocked` | 4/23 | 679,687,689-690,692 | ramo da carta que nenhuma partida de 1.200 + as fixtures exercitou. Alcançar: `tools/conferencia/gravar_cobertura.py <Herói>` com mais candidatas, ou uma mesa dirigida |
| `server/app.py::_game_ttl_days` | 4/5 | 58-61 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/app.py::lifespan` | 4/31 | 98,103,130-132 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL). Alcançar: reiniciar o Python no meio de uma partida e reabrir (o `matar_e_continuar.py` só existe para o Rust), com `GOA2_GAME_TTL_DAYS` pequeno para a limpeza |
| `server/game_logger.py::delete_game_logs` | 4/6 | 295-299 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `server/rate_limit.py::CreationLimiter._maybe_sweep` | 4/7 | 75-78 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/replay.py::_replay_ttl_days` | 4/5 | 110-113 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `server/shares.py::bake_share` | 4/22 | 347-352 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/time_control.py::_apply_planning_timeout` | 4/31 | 368,386-389 | retomada e prazo do relógio (`resume_timers`, prazo de planejamento). Alcançar: pausar e retomar a partida com relógio pelo override |
| `server/time_control.py::stop_timers` | 4/14 | 832-834,836 | retomada e prazo do relógio (`resume_timers`, prazo de planejamento). Alcançar: pausar e retomar a partida com relógio pelo override |
| `server/time_control.py::merge_timer_events` | 4/5 | 841-844 | retomada e prazo do relógio (`resume_timers`, prazo de planejamento). Alcançar: pausar e retomar a partida com relógio pelo override |
| `server/ws.py::_capture_broadcast` | 4/34 | 292-293,297,313 | mensagem do cliente fora de ordem ou malformada, ou expiração de override. Alcançar: sonda de sala (`sala-dif-*`) com o caso |
| `server/ws.py::broadcast` | 4/5 | 399-402 | mensagem do cliente fora de ordem ou malformada, ou expiração de override. Alcançar: sonda de sala (`sala-dif-*`) com o caso |
| `domain/board.py::Board.get_zone_for_hex` | 3/7 | 117-120 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/input.py::InputOption.from_value` | 3/12 | 116-117,123 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/input.py::InputRequest.to_dict` | 3/48 | 261,308-309 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/models/card.py::Card.get_base_stat_value` | 3/22 | 289,294,296,315 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/state.py::GameState.get_performing_card` | 3/16 | 656-658,663 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/filters_geometry.py::SpaceBehindEmptyFilter.apply` | 3/25 | 496,502-503,505,507,511,516,524 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_hex.py::AdjacentToTerrainFilter.apply` | 3/20 | 307,318-319,323-324 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_hex.py::AdjacentToObstaclesFilter.apply` | 3/21 | 351,355,368-369 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_hex.py::AdjacentSpawnPointFilter.apply` | 3/29 | 546-547,550,579-580 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/overrides.py::_detach_card` | 3/20 | 426-428 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/persistence.py::save_game` | 3/18 | 79,81-83 | save do estado em JSON, do Python (o Rust guarda o log, `servidor-rust.md` 5.2). caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `engine/persistence.py::load_game` | 3/4 | 98-100 | save do estado em JSON, do Python (o Rust guarda o log, `servidor-rust.md` 5.2). caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `engine/phases.py::pass_turn` | 3/15 | 104,108,117,119-121,123 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/steps/cards.py::SetCardInitiativeStep._overwrite_until_end_of_turn` | 3/7 | 143-145,147-149 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/cards.py::ResolvePreActionDiscardStep.resolve` | 3/45 | 334,340,345,349-352,360,362,366,386,390 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/cards.py::PerformCardActionStep.resolve` | 3/72 | 2020,2026,2029,2041-2042,2046,2059-2060,2153,2160,2163-2164 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/combat.py::SpendAdditionalLifeCounterStep.resolve` | 3/22 | 2165,2169,2173,2177,2200,2202-2203,2212 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/effects.py::OfferPassiveStep.resolve` | 3/34 | 703,707,719-720,729-730,733,737 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/effects.py::MarkPassiveUsedStep.resolve` | 3/16 | 836,844-846,850 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/markers.py::PlaceTokenStep.resolve` | 3/45 | 136-137,158,160-162,166,192 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/movement.py::TriggerMineStep.resolve` | 3/27 | 761,763,767-768 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/phases.py::FinalizeHeroTurnStep.resolve` | 3/26 | 116,122,131 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/pieces.py::SpawnHeroPieceStep._origin_hex` | 3/6 | 132-134 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/pieces.py::SpawnHeroPieceStep.resolve` | 3/28 | 178-179,207,210 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/selection.py::MultiSelectStep.resolve` | 3/39 | 560-561,566-567,582,586,606,621,624 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/selection.py::ResolveTieBreakerStep.resolve` | 3/64 | 802,827-828,847,863,881,884 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/spells.py::WishSequenceStep.resolve` | 3/20 | 159,173-174,179 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/utility.py::CheckUnitTypeStep.resolve` | 3/18 | 632-634,641-642,644-645 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/steps/utility.py::CombineBooleanContextStep.resolve` | 3/12 | 674-675,677-678 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/validation_actions.py::ActionValidationMixin.can_repeat_action.blocking_effect` | 3/14 | 210,213-216 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/validation_effects.py::EffectValidationMixin._get_zone_for_hex` | 3/5 | 127-130 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/validation_movement.py::MovementValidationMixin.can_move` | 3/28 | 55,60,73,84 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `scripts/tigerclaw_effects.py::CloakAndDaggersEffect.get_passive_steps` | 3/37 | 1043,1048,1054,1069,1079-1080,1109,1111 | ramo da carta que nenhuma partida de 1.200 + as fixtures exercitou. Alcançar: `tools/conferencia/gravar_cobertura.py <Herói>` com mais candidatas, ou uma mesa dirigida |
| `server/bug_reports.py::_count_replay_decisions` | 3/28 | 61,64,72,75-76,82-85 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/game_logger.py::GameLogger.close` | 3/4 | 282-284 | caminho do reinício do servidor com partida em andamento e da limpeza por idade (TTL) |
| `server/replay.py::ReplayCursor.seek` | 3/14 | 731-733 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/routes_shares.py::get_shared_state` | 3/22 | 104-107,118 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/shares.py::_remove_game_index` | 3/11 | 148-152 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/shares.py::share_for_game` | 3/24 | 566-568,571 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/shares.py::share_for_game.indexed` | 3/16 | 522-524,536-537 | ramo de servidor que as sondas não alcançam (erro de disco, TTL, token de outro jogo). Alcançar: sonda de erro dirigida |
| `server/time_control.py::reconcile_game_clock` | 3/64 | 155,158-160,251-252 | retomada e prazo do relógio (`resume_timers`, prazo de planejamento). Alcançar: pausar e retomar a partida com relógio pelo override |
| `domain/board.py::Board.lane` | 2/6 | 80-81,85 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/input.py::parse_hex_selection` | 2/9 | 39,41,44-45 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/models/unit.py::Hero.resolve_current_card` | 2/15 | 170-172,174 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/models/unit.py::Hero.swap_cards.get_loc` | 2/11 | 220,227 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/state.py::GameState._migrate_legacy_lane_fields` | 2/9 | 344,347 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/state.py::GameState.unify_card_references` | 2/26 | 474,485 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `domain/state.py::GameState.get_card_by_id` | 2/23 | 611,616-617 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/effect_manager.py::EffectManager.create_effect` | 2/26 | 106,112 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/effects.py::CardEffectRegistry._register` | 2/7 | 431-433 | ramo de regra que nenhuma partida exercitou. Alcançar: mesa dirigida |
| `engine/filters_base.py::revalidate_filter` | 2/6 | 63,65 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_cards.py::CardsInContainerFilter.apply` | 2/21 | 97,107-108,110 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_geometry.py::LineBehindTargetFilter.apply` | 2/33 | 47,49,53,57,62,67,73 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_geometry.py::FarthestEmptyAdjacentFilter.apply` | 2/25 | 332,336,338,340,346 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_geometry.py::ClearLineOfSightFilter.apply` | 2/39 | 618,623,627,631,634,638-639,644 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_geometry.py::BetweenHexesFilter.apply` | 2/22 | 821,825,830,834,840-841 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_hex.py::HexBatchCompletableFilter._chosen_hexes` | 2/13 | 207-208,210,212 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_hex.py::TerrainFilter.apply` | 2/8 | 277,284 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |
| `engine/filters_hex.py::HasEmptyNeighborFilter.apply` | 2/16 | 677-678,680,693 | ramo do passo ou filtro que nenhuma partida exercitou (em geral um alvo ou uma entrada rara). Alcançar: mesa dirigida da carta que o monta |

(mais 175 funções menores, no JSON)

#### Classe 2: beta

6 funções, 54 linhas.

| Função | Não exec./total | Linhas | Nota |
|---|---|---|---|
| `engine/steps/cards.py::RevealHandCardStep.resolve` | 20/21 | 1587-1588,1590-1593,1595-1600,1602,1609-1612,1614-1615,1623 | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `engine/steps/cards.py::LoseCoinsStep.resolve` | 14/15 | 1540-1541,1543-1548,1550-1554,1556 | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `scripts/cordelia_effects.py::JinxEffect.should_offer_passive` | 11/12 | 635,645-646,648-651,658,660,662,670 | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `scripts/cordelia_effects.py::WitchingHourEffect.get_action_prevention_reason` | 5/26 | 746,757-760 | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `scripts/cordelia_effects.py::JinxEffect.get_passive_steps` | 3/4 | 680-682 | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |
| `scripts/cordelia_effects.py::_TroubleBrewingEffect.build_steps` | 1/5 | 524 | beta (`is_playtest`): a Cordelia só entra quando sair oficialmente |

#### Classe 3: defesa ou código morto

328 funções, 933 linhas.

| Função | Não exec./total | Linhas | Nota |
|---|---|---|---|
| `engine/steps/combat.py::RespawnMinionAtHexStep._resolve_legacy` | 45/46 | 1407-1409,1412-1415,1418-1420,1422-1426,1428-1430,1433-1439,1442,1445-1447,1458,1463-1473,... | legado: ninguém monta o passo sem `lane_bound=True` (Dodger e Gydion usam o modo da faixa) |
| `engine/steps/combat.py::RespawnMinionStep.resolve` | 33/34 | 1134-1136,1138-1140,1142,1145-1147,1149-1150,1155-1156,1158,1160-1162,1164-1170,1173,1175-... | a classe nunca é montada (o jogo usa `RespawnMinionAtHexStep`) |
| `engine/steps/cards.py::ResolveCardTextStep.resolve` | 25/40 | 662,676,686-688,690,695,697,699-701,703,705-706,708,710-712,714,716-720,722 | o ramo é a carta sem efeito registrado; as 618 do jogo têm (o Rust aborta num `not_ported!`, que nenhuma carta alcança) |
| `server/routes_games.py::give_gold_cheat` | 24/25 | 563-565,567-568,570-571,573-574,576-578,580-581,583,588-591,595,601,609-610,612 | nenhuma referência em `src/`: código morto |
| `server/routes_games.py::rollback_action` | 23/24 | 524-526,528-531,534-538,543-553 | nenhuma referência em `src/`: código morto |
| `engine/steps/effects.py::CancelEffectsStep.resolve.effect_matches` | 22/22 | 478-480,482,486,488-489,491-497,499-505,507 | só o exemplo da docstring monta o passo |
| `engine/map_logic.py::count_enemies` | 17/18 | 120-122,124-130,132-137,139 | nenhuma referência em `src/`: código morto |
| `server/routes_games.py::set_ready` | 17/18 | 174-185,204,206,208,210-211 | nenhuma referência em `src/`: código morto |
| `domain/input.py::InputResponse.from_legacy` | 16/17 | 343,345-358,360 | nenhum chamador (só aparece em comentário) |
| `engine/rules.py::validate_attack_target` | 14/15 | 450-451,463-464,467-474,476-477 | nenhuma referência em `src/`: código morto |
| `server/shares.py::migrate_share_to_groups` | 14/15 | 447-450,452-453,462,464-467,469-471 | migração de dado gravado por versão antiga do Python |
| `engine/persistence.py::load_all_games` | 12/13 | 158-161,163-169,171 | nenhuma referência em `src/`: código morto |
| `engine/steps/effects.py::CancelEffectsStep.resolve` | 11/12 | 475-476,509-514,516-517,519 | só o exemplo da docstring monta o passo |
| `engine/steps/selection.py::AskConfirmationStep.resolve` | 10/11 | 758-761,763-764,766-768,770 | só um teste do Python monta o passo |
| `server/game_logger.py::GameLogger.__init__` | 10/34 | 39-40,49-53,65-67 | método especial de utilidade |
| `server/shares.py::_ensure_legacy_shares_indexed` | 10/26 | 165,168,174-179,188,194 | migração de dado gravado por versão antiga do Python |
| `domain/models/unit.py::Hero.initialize_state` | 8/9 | 321-323,326-327,331-332,334 | nenhuma referência em `src/`: código morto |
| `engine/steps/markers.py::MoveTokenStep.resolve` | 8/29 | 893,898,902-903,917-918,927-928 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/movement.py::DirectionalMoveUnitsStep.resolve` | 8/73 | 1507,1511,1518,1524,1545,1563,1570,1572 | só defesa (`raise`, retorno vazio, log) |
| `server/bug_reports.py::_normalize_decision_index` | 8/11 | 93-100 | migração de dado gravado por versão antiga do Python |
| `engine/steps/cards.py::ConvertCardToItemStep.resolve` | 7/22 | 2433,2437,2442,2446-2447,2451-2452 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/combat.py::DefeatUnitStep.resolve` | 7/91 | 506,520,528,531,537-538,547 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/effects.py::CancelEffectsStep._get_scope_origin` | 7/8 | 528-534 | só o exemplo da docstring monta o passo |
| `engine/validation_effects.py::EffectValidationMixin._is_card_in_played_state` | 7/8 | 57-59,62-63,65,67 | nenhuma referência em `src/`: código morto |
| `server/routes_games.py::get_game_view` | 7/8 | 256-262 | nenhuma referência em `src/`: código morto |
| `domain/hex.py::parse_hex_key` | 6/7 | 26,28-32 | nenhuma referência em `src/`: código morto |
| `domain/models/unit.py::Hero.return_card_to_deck` | 6/7 | 308-313 | nenhum chamador (só aparece em comentário) |
| `engine/filters_hex.py::FastTravelDestinationFilter._origin` | 6/22 | 805,811,815,819,823,828 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/cards.py::SwapCardStep.resolve` | 6/33 | 952,956,964-965,983-984 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/cards.py::SwapResolvedCardsStep.resolve` | 6/25 | 1228,1236,1240,1245,1256,1262 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/combat.py::ResolveCombatStep.resolve` | 6/45 | 299-301,307-309 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/effects.py::CancelEffectsStep._hex_in_scope` | 6/7 | 537-540,543-544 | só o exemplo da docstring monta o passo |
| `engine/steps/reactions.py::ResolveDefenseTextStep.resolve` | 6/37 | 282,290-291,301-302,342 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/utility.py::ComputeHexStep.resolve` | 6/23 | 924,929,933,938,942,948 | só defesa (`raise`, retorno vazio, log) |
| `server/shares.py::migrate_share_to_groups.render` | 6/6 | 455-460 | migração de dado gravado por versão antiga do Python |
| `domain/models/unit.py::Hero.get_effective_initiative` | 5/6 | 118-119,121-123 | nenhuma referência em `src/`: código morto |
| `engine/filters_hex.py::HexBatchCompletableFilter.apply` | 5/17 | 108,110,112,118,121 | só defesa (`raise`, retorno vazio, log) |
| `engine/rules.py::is_immune_to_actor` | 5/44 | 225,229,232,236,272 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/cards.py::RetrieveCardStep.resolve` | 5/41 | 1299,1305,1310,1314,1337 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/effects.py::ScheduleActionControlStep.resolve` | 5/20 | 394,397,405,408,411 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/movement.py::SwapUnitsStep.resolve` | 5/36 | 1040,1065,1068,1079,1088 | só defesa (`raise`, retorno vazio, log) |
| `engine/validation_terrain.py::TerrainValidationMixin.is_obstacle_for_actor` | 5/48 | 75,89,94,100,110 | só defesa (`raise`, retorno vazio, log) |
| `server/shares.py::position_path` | 5/6 | 380-384 | migração de dado gravado por versão antiga do Python |
| `domain/input.py::InputRequest.__getitem__` | 4/5 | 194-197 | método especial de utilidade |
| `engine/effect_manager.py::EffectManager.activate_effect_by_id` | 4/5 | 376-379 | nenhum chamador (só aparece em comentário) |
| `engine/effect_manager.py::EffectManager.deactivate_effect_by_id` | 4/5 | 384-387 | nenhum chamador (só aparece em comentário) |
| `engine/filters_geometry.py::CoMoverValidHexFilter.apply` | 4/27 | 701,706,711,714 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/cards.py::RestoreCardInitiativeStep.resolve` | 4/5 | 171-174 | legado: só com `rules_version` abaixo de 3 (`HURRY_UP_INITIATIVE_OVERRIDE`) |
| `engine/steps/cards.py::StealCoinsStep.resolve` | 4/23 | 1726,1730,1734,1739 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/cards.py::ResolveUpgradesStep._is_legal_upgrade` | 4/9 | 2522-2523,2528,2533 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/cards.py::ResolveUpgradesStep._get_upgrade_options` | 4/23 | 2545,2549,2557,2563 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/combat.py::SnapshotAdjacentHeroesStep.resolve` | 4/28 | 78-79,94,98 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/combat.py::LanePushStep.resolve` | 4/33 | 1795-1796,1800-1801 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/effects.py::CancelEffectsStep._get_effect_origin` | 4/5 | 522-525 | só o exemplo da docstring monta o passo |
| `engine/steps/effects.py::CancelEffectsStep._get_zone_for_hex` | 4/5 | 554-557 | só o exemplo da docstring monta o passo |
| `engine/steps/movement.py::MoveSequenceStep.resolve` | 4/52 | 337,383,385,389 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/pieces.py::RazzleMirroredPushStep._mirror_destination` | 4/20 | 453,461,468,470 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/selection.py::RevealAndResolveGuessStep.resolve` | 4/27 | 1169,1176,1180,1185 | só defesa (`raise`, retorno vazio, log) |
| `engine/steps/utility.py::CountAdjacentEnemiesStep.resolve` | 4/21 | 585-586,592-593 | só defesa (`raise`, retorno vazio, log) |
| `scripts/gydion_effects.py::TheArchwizardEffect.should_offer_passive` | 4/12 | 131,133,136,142 | só defesa (`raise`, retorno vazio, log) |

(mais 268 funções menores, no JSON)

#### Classe 4: ferramenta ou IA

39 funções, 266 linhas.

| Função | Não exec./total | Linhas | Nota |
|---|---|---|---|
| `server/bots.py::_maybe_plain_advance` | 32/48 | 798,803,808,831-835,839,841-849,853,855-858,863-868,870-871,873 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::_bot_drive_worker` | 30/76 | 485,502,510,521,523,525,544-545,550,554-556,560,564,566,570,591-594,599-602,620-621,632-63... | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bot_factory.py::agent_for_spec` | 21/52 | 106,108,114,116-117,120,125-126,130,132,138,143,150,152-153,167-170,212,230 | IA com dono em `docs/pesquisa/bot-no-rust.md` |
| `server/bounded_compute.py::bounded_inspect_next_decision` | 21/63 | 294-301,309,319-323,330,340-344,350 | IA com dono em `docs/pesquisa/bot-no-rust.md`: processos de busca do bot |
| `server/bots.py::_apply_bot_decision` | 20/53 | 678,684,687,691,710-711,715,722-723,732-733,737,744-745,752-755,759,762 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::auto_ready_bot_heroes` | 17/23 | 1066,1071-1076,1080,1085-1092,1097 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::cancel_all_bot_tasks` | 16/29 | 1141-1143,1145,1159,1164-1165,1175-1176,1179,1183-1186,1197,1203 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `engine/filters_units.py::is_attack_immune_to_actor` | 15/16 | 265-266,268-269,274-284 | só `automata/` (IA) chama |
| `server/bots.py::_is_decision_still_valid` | 11/31 | 181,185,189,194,197,204,207,209,211,217,219 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bot_factory.py::_runtime_requirements` | 8/9 | 57,62-63,65-69 | IA com dono em `docs/pesquisa/bot-no-rust.md` |
| `server/bots.py::start_bot_lifecycle` | 7/21 | 1007,1014,1021,1027,1029,1032,1034 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/workers.py::run_heavy` | 6/11 | 90,94-96,101-102 | IA com dono em `docs/pesquisa/bot-no-rust.md`: pré-aquecimento dos processos de busca |
| `domain/card_knowledge.py::_ordinary_hypotheses` | 5/31 | 81,90,99,109,116 | IA com dono em `docs/pesquisa/bot-no-rust.md`: o sorteio da mão escondida (`determinize`) |
| `server/bounded_compute.py::get_compute_semaphore` | 5/12 | 83-87 | IA com dono em `docs/pesquisa/bot-no-rust.md`: processos de busca do bot |
| `server/workers.py::_discard_heavy_pool` | 5/6 | 71-74,78 | IA com dono em `docs/pesquisa/bot-no-rust.md`: pré-aquecimento dos processos de busca |
| `scripts/rogue_effects.py::VenomStrikeEffect.get_steps` | 4/5 | 41,43-44,46 | herói de teste do Python (fora do registro de heróis; só `tests/` o cria) |
| `server/bot_factory.py::_resolve_artifact_reference` | 4/7 | 49-50,52-53 | IA com dono em `docs/pesquisa/bot-no-rust.md` |
| `server/bots.py::_record_replay` | 4/15 | 311,318-319,321 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `domain/card_knowledge.py::_matches_reveals` | 3/16 | 154-156 | IA com dono em `docs/pesquisa/bot-no-rust.md`: o sorteio da mão escondida (`determinize`) |
| `server/bots.py::_log_action_specific` | 3/14 | 357,364-365 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bounded_compute.py::reset_bounded_compute_metrics` | 3/4 | 64-66 | IA com dono em `docs/pesquisa/bot-no-rust.md`: processos de busca do bot |
| `server/bounded_compute.py::_fallback_inspect` | 3/6 | 180-181,187 | IA com dono em `docs/pesquisa/bot-no-rust.md`: processos de busca do bot |
| `domain/card_knowledge.py::_owner_commitments` | 2/9 | 213,216 | IA com dono em `docs/pesquisa/bot-no-rust.md`: o sorteio da mão escondida (`determinize`) |
| `domain/card_knowledge.py::build_public_card_knowledge` | 2/23 | 250,257 | IA com dono em `docs/pesquisa/bot-no-rust.md`: o sorteio da mão escondida (`determinize`) |
| `scripts/rogue_effects.py::RogueSkillGoldEffect.get_steps` | 2/3 | 86,88 | herói de teste do Python (fora do registro de heróis; só `tests/` o cria) |
| `server/bots.py::_registry_still_owns` | 2/5 | 462-463 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::_is_runnable_for_bots` | 2/9 | 909,915 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bounded_compute.py::bounded_inspect_next_decision.release` | 2/11 | 252-253 | IA com dono em `docs/pesquisa/bot-no-rust.md`: processos de busca do bot |
| `domain/card_knowledge.py::enumerate_static_loadout_hypotheses` | 1/6 | 185 | IA com dono em `docs/pesquisa/bot-no-rust.md`: o sorteio da mão escondida (`determinize`) |
| `scripts/rogue_effects.py::SlipperyGroundEffect.get_steps` | 1/2 | 65 | herói de teste do Python (fora do registro de heróis; só `tests/` o cria) |
| `server/bot_factory.py::get_or_build_agents` | 1/13 | 244 | IA com dono em `docs/pesquisa/bot-no-rust.md` |
| `server/bots.py::_snapshot_pending_request` | 1/6 | 123 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::_ApplyDecisionOutcome.stale` | 1/2 | 245 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::_ApplyDecisionOutcome.failed` | 1/2 | 249 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::_log_result` | 1/16 | 273 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::schedule_bot_drive` | 1/11 | 942 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bots.py::schedule_bot_drive._clear_reference` | 1/7 | 965 | IA com dono em `docs/pesquisa/bot-no-rust.md` (o `random` já está em `server/src/bots.rs`) |
| `server/bounded_compute.py::_timeout_for_owner` | 1/6 | 113 | IA com dono em `docs/pesquisa/bot-no-rust.md`: processos de busca do bot |
| `server/workers.py::prewarm_heavy_pool` | 1/2 | 112 | IA com dono em `docs/pesquisa/bot-no-rust.md`: pré-aquecimento dos processos de busca |

<!-- cobertura:fim -->
