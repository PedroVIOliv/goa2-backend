# O bot no Rust: desenho

> Versão 8 · 09/12/2026 · B7 pronto (o sorteio do oculto, `goa2_bot::determinize`, sorteia o mesmo que o Python e deixa o gerador na mesma posição em 6.707 chamadas gravadas, 1v1, 2v2 e 3v3, com os caminhos de reserva das hipóteses e o "terminei" do Emmitt; 64.770 sorteios por segundo contra 518, 125×, sem crescer; a regra de "o que o herói vê" é uma só, `visibility::card_visible_to`, com a segunda carta consertada; o bot `random` do servidor usa as escolhas do `RandomBot`): prova, régua e memória na seção 3.7, seções 6.1 e 8 atualizadas. Versão 7 · 09/12/2026 · B4 pronto (a tradução da posição para a rede confere bit a bit com o que o Python grava: 2.372 linhas de 9 partidas, 467.452 tensores; e o Rust traduz sem erro, com a contagem de linhas do `meta.json`, outras 17 partidas; 4.346 traduções de jogada por segundo contra 24,6 no Python, 177×, ainda com a visão em JSON, que é metade do tempo e quase todas as alocações): prova e régua na seção 3.7, seções 3.3 e 8 atualizadas. Versão 6 · 09/12/2026 · B3 pronto (a regra de bolso inteira: respostas aos 13 tipos de pedido do motor, ensaios e upgrade; guiada, confere nota a nota, nos 64 bits, as 3.136 decisões de pedido de 16 partidas e, solta, joga as 16 só pela semente com a lista de lances igual à do Python; 23,3 partidas por segundo contra 0,033 do Python, 709×, em 13,3 MB contra 902 MB): prova, régua e memória na seção 3.7, seção 8 atualizada. Versão 5 · 09/12/2026 · B5 e B6 prontos (a rede escrita à mão confere com o PyTorch nas 536 linhas do B0, a 8,9e-6 na jogada e 7,7e-7 no valor, e avalia em 1,2 a 1,4 ms contra 18 a 20 do PyTorch; o `.npz` e o `meta.json` saem do Rust e o Python os lê e treina neles): régua e conferência na seção 4.5, seções 3.4, 4.1, 4.3, 4.4, 5 e 8 atualizadas. Versão 4 · 09/12/2026 · B3 parte 1 pronta (o planejamento da regra de bolso confere com o Python nota a nota, 64 bits, em 629 decisões; M3 e M4 (a) e (b) entregues, mais o conhecimento público do baralho, que era do B7): prova e régua na seção 3.7, tabela 6.1 e seção 8 atualizadas. Versão 3 · 09/12/2026 · B2 e M2 prontos (condutor, bot aleatório igual ao do Python e parada antes de um passo; o bot virou o crate `bot/`): material e régua do bot aleatório na seção 3.7, M1 conferido com as partidas do B0, seção 8 atualizada. Versão 2 · 09/12/2026 · refeito contra o motor de hoje (32 heróis, pedidos, eventos e visões já conferidos): tabela 6.1 e fatias M1 a M4 com o arquivo e a função de cada item, a referência anda para o `bd1adbe` (a busca agora pula a raiz que a regra de bolso já decidiu, seção 2), B0 e B1 prontos (seção 3.7). Versão 1 · 07/12/2026: o caminho quente medido no Python, o que portar, como conferir, a rede nos três alvos, a interface com o motor, as decisões e o plano em fatias.

Desenho da parte quente do bot no Rust (busca, regra de bolso, tradução da posição para a rede, a rede e a geração de partidas), antes de soltar devs nela.

**Fontes.** O código da referência (`/var/www/html/goa2/goa2-backend.wt/ludoroo-ai`; caminhos `automata/...` e `goa2/...` são relativos a `src/` de lá). A versão 1 leu o commit `dc95744`; a versão 2 grava e confere contra o `bd1adbe` (o HEAD do worktree em 09/12: o primeiro commit novo, `6f73357`, mexe em `automata/search/ismcts/engine.py`, `strategy.py` e `training/native_generation.py`; os outros dois só em `docs/`; as regras, `src/goa2`, são idênticas às do `dc95744`). Também `docs/ia/bot-goa2-por-dentro.md` da referência, o motor Rust deste repositório (a versão 1 leu o `4577b32`; a 2, o `18ab20b` da `main`) e os tickets 03, 05 e 07. Os nomes de arquivo e função do Rust citados na seção 6.1 são os de 09/12.

**Como medi.** Tudo no PC, nas cpus 4-7,12-15, com `nice 19`, enquanto a geração de produção ocupava as cpus 0-3,8-11. Os scripts ficaram fora do git; o que cada um faz está em "Como medi", no fim. O que não confirmei no código ou por medição está marcado **não confirmado**; o que é conta minha está marcado **estimativa**.

## Resumo

1. **Produção hoje** é o degrau 2: `gen1_selfplay_npz --hybrid --iterations 9 --parent runs/gen1/h3-b-model`. A cada lance, a busca roda 9 simulações de 2 rodadas com a regra de bolso jogando por todos, e a rede dá a nota no fim de cada uma.
2. **Onde o tempo vai (medido):** 94% na busca. Dentro dela, o motor avançando regras é ~38% do total, a regra de bolso ~32% (com o que ela pede ao motor) e a folha ~20% (tradução 10%, rede 7%). Gravar as linhas de treino é 3%.
3. **Achado sobre a produção:** com 9 simulações, a trava nunca deixa a busca contrariar a regra de bolso. Em 91 de 91 decisões medidas o lance ficou entre as favoritas da regra de bolso; em 53 delas a favorita era única e as 9 simulações não mudaram nada (decisão 4).
4. **Portar:** o laço da partida, a regra de bolso, a busca com a trava, o sorteio do oculto, a tradução, a conta da rede e a gravação. São cerca de 14 mil das 46 mil linhas de `src/automata`. **Fica no Python:** o treino, a definição da rede, as tabelas da tradução e os gravadores da conferência.
5. **Conferir:** com partidas gravadas pelo próprio gerador de produção (semente, lista de lances e tensores), agora em 1v1, 2v2 e 3v3 com os 32 heróis (B0, seção 3.7). Regra de bolso e busca: lances idênticos, com o mesmo sorteio do Python. Tradução: tensores idênticos bit a bit (**feito no B4**, seção 3.7). Rede: mesma nota com tolerância de 1e-5.
6. **Rede:** escrever a conta à mão no Rust, lendo os pesos de um arquivo simples. Roda igual nas três máquinas, não exige mexer no modelo Python e cabe com folga no Pi. Placa de vídeo só depois de medir.
7. **Formato de troca:** não muda. O Rust grava os mesmos `.npz` e o mesmo `meta.json`; o treino lê sem alteração.
8. **O motor precisa ganhar** (versão 2, conferido no código de 09/12): a ordem crua das opções e os eventos como dado **já existem e já são conferidos**; a parada antes de um passo (M2) **entrou no B2** (09/12); falta uma chave só para os números do pedido, hoje presa à de eventos e textos (M3), e as consultas isoladas e o sorteio do oculto (M4). A seção 8 tem o tamanho de cada uma.

## 1. O caminho quente no Python

### 1.1 O que roda a cada lance

Montagem do bot de produção: `automata/training/native_generation.py:726` (`_hybrid_agent`). Um agente por time, com três instâncias da regra de bolso (`HeuristicAgent`, `live_hints=True`): uma que sugere e joga nas simulações, uma só da folha e uma que decide o upgrade. Configuração efetiva da busca: 9 iterações, simulação até 2 viradas de rodada (`BOUNDED_CONTINUATION`, `cutoff_limit=2`), exploração 1,4, raiz com peso 1,5 na sugestão, sem prazo.

| Etapa | Onde | O que faz |
|---|---|---|
| Laço da partida | `automata/harness/game_runner.py:251` (`continue_game`) | pergunta quem decide, chama o bot, aplica, observa fronteiras, até o fim do jogo |
| Quem decide | `automata/runtime/driver.py:292` (`inspect_next_decision`) | planejamento (`:532`) ou pedido do motor (`:598`); filtra o pedido de upgrade |
| Entrada do bot | `automata/agents/ismcts_agent.py:117`, `:157` | monta as opções legais e a raiz; upgrade vai direto para a regra de bolso, sem busca |
| Busca | `automata/search/ismcts/engine.py:2081` (`search`) | valida a raiz (1 cópia do estado), pede a sugestão da regra de bolso, roda as simulações. Raiz de opção única volta sem simular |
| Uma simulação | `engine.py:1748` (`_simulate`) | sorteia o oculto, desce na árvore, abre um lance, simula, avalia, devolve a nota |
| Sorteio do oculto | `automata/runtime/determinize.py:27` | copia o estado; no planejamento, sorteia a mão e a carta jogada de cada outro herói (inclusive colegas) com `goa2/domain/card_knowledge.py`; fora do planejamento é só a cópia |
| Simulação de 2 rodadas | `engine.py:1597` (`_rollout`) | a regra de bolso joga por todos (`automata/search/continuation.py:38`) até a rodada passar de início + 2 |
| Regra de bolso | `automata/agents/heuristic_agent.py:201` (`choose_planning`), `:818` (`choose_input`) | dá nota a cada carta (`score_card` `:215`) ou opção (`score_option` `:861`) e pega a maior; lê a receita das cartas (`_text_open` `:1545`, `_walk_text` `:1624`) e ensaia em cópias do jogo |
| Motor | `goa2/engine/session.py:117` (`advance`), `handler.py:48` (`process_stack`), `probe.py:59` (`choice_does_something`) | avança as regras entre uma decisão e outra; o menu de ação ensaia cada opção numa cópia |
| Folha | `automata/search/learned.py:154` (`HybridLeaf.evaluate`) | se a posição não é fronteira estável, mais uma cópia e a regra de bolso joga até a próxima; aí traduz e chama a rede. Fim de jogo vale ±1 sem rede |
| Tradução | `automata/observation/projector.py:86` → `graph/encoder.py:800` → `models/shared_encoder/schema/feature_schema.py:1246` → `batching.py:612` | visão do jogador → grafo (peças e ligações) → números → lote de 1 |
| Rede | `automata/models/shared_encoder/gen1_model.py:264` (`forward_stable_value`) | uma chamada por simulação, lote de 1, 1 thread, só a cabeça de "quem ganha" |
| A trava | `engine.py:401` (`choose_root_action`) | escolhe o lance: a favorita da regra de bolso, salvo evidência contra ela |
| Gravar a jogada | `native_generation.py:516` (`_PlayedRootRecorder.select`) | traduz a raiz (`automata/observation/decision_encoder.py:237`) e grava o lance jogado como alvo; sem rede |
| Upgrade | `heuristic_agent.py:1410`, `:2085` (`_upgrade_trial`) | no lance real, cada opção joga 2 rodadas numa cópia; vira linha de jogada com as notas |
| Linhas de valor | `automata/harness/value_boundaries.py:56` → `automata/training/native_npz.py:245` | a cada fronteira estável, uma linha por herói que decidiu desde a anterior; sem rede |
| Ids estáveis | `game_runner.py:191` | reescreve os ids aleatórios do motor a cada lance; no Rust deixa de existir |

A cabeça de jogadas da rede não é chamada na geração hybrid. A busca guiada pela rede (`LearnedSearchPolicy`) e o professor do degrau 3 (`MoveValueTeacher`) existem no código, mas estão fora da produção.

### 1.2 Quanto custa

**Tempo real, sem perfilador.** Partida 2v2 LONG da d2b (seed 400002: Ursafar e Wasp contra Tigerclaw e Hanu), 2 rodadas, 275,3 s, 128 decisões de raiz (91 com 2 ou mais opções, 819 simulações). As fatias de baixo se sobrepõem: cada uma inclui o que está dentro dela.

| Peça | Tempo | Parte | Por unidade |
|---|---|---|---|
| Busca | 258,8 s | 94,0% | 2,84 s por decisão com escolha |
| — simulações de 2 rodadas, com a folha | 243,7 s | 88,5% | 0,30 s por simulação |
| — — folha inteira | 53,9 s | 19,6% | 66 ms |
| — — — tradução | 28,4 s | 10,3% | 35 ms |
| — — — rede | 19,7 s | 7,1% | 24 ms |
| — — — jogar até a fronteira | 5,8 s | 2,1% | — |
| Regra de bolso (chamadas mais externas, com o que ela pede ao motor) | 88,7 s | 32,2% | 27 escolhas de carta e 90 respostas por simulação |
| Motor avançando regras fora da regra de bolso (por diferença) | ~105 s | ~38% | — |
| Gravar a linha de jogada da raiz | 5,5 s | 2,0% | 43 ms por raiz |
| Linhas de valor | 2,8 s | 1,0% | 72 ms por fronteira |
| Upgrade (ensaio no lance real e sorteio nas simulações) | 6,2 s | 2,3% | ~0,3 s por opção ensaiada (medido à parte, abaixo) |
| Sorteio do oculto | 0,7 s | 0,3% | 0,9 ms |

**Por camada, com `cProfile`** (a mesma partida, 1 rodada, 391,8 s; sem ele, 153,7 s). O perfilador multiplica o tempo por 2,55 e pesa mais no código de muitas chamadas pequenas, então a tabela serve para ver a ordem de grandeza de cada camada, não para somar com a de cima. Tempo próprio, sem os filhos:

| Camada | Parte |
|---|---|
| Motor de regras (modelos de domínio 18,8%, passos 11,0%, regras e ensaio 9,5%, filtros 6,4%, validação 4,4%) | 50,3% |
| Funções internas do Python chamadas por todas as camadas (`isinstance`, `dict.get`, `hash`...) | 23,8% |
| Cópia profunda do estado | 7,1% |
| Pydantic (criar e validar objetos) | 6,4% |
| Tradução (visão e grafo 2,3%, números 2,8%, lote 0,9%) | 6,0% |
| Regra de bolso, só o código dela | 3,4% |
| Rede (código do modelo e PyTorch; as contas em si caem nas "funções internas", e o acumulado da chamada é 3,4%) | 1,9% |
| Busca, só o código dela | 1,0% |
| Gravação | 0,05% |

**Contagens por simulação** (do perfil): 41 cópias do estado (31 do ensaio do menu do motor, ~8 dos ensaios da regra de bolso, 2 da busca), 100 avanços do motor, 1 avaliação da rede.

**Outras medidas:**
- Cópia do estado: 0,95 ms no Python (partida 3v3 da regra de bolso). No Rust, na versão 1: **894 ns e ~32 alocações** (1v1 Arien × Brogan, média de 368 pontos de retomada, pilha vazia); na versão 2, depois da passada `performance-1`: **0,31 µs e 4 blocos** (outra medida, o `--diag` da régua).
- Uma opção de upgrade ensaiada: 0,30 s, 35 cópias, 79 avanços e 642 passos do motor. Numa partida 3v3 só de regra de bolso (29,9 s com os contadores ligados), os 94 ensaios somam ~28 s.
- A rede sozinha (h3-b, lote de 1, 1 thread), medida fora da geração: 26 a 31 ms por avaliação (dentro da geração, 24 ms em média). Desses, 28 ms são das 2 camadas de mensagens e 16,5 ms só das 3.242 ligações fixas de vizinhança do tabuleiro. Lote de 64 na CPU dá 31 a 36 ms por posição: juntar em lote não ajuda sem placa de vídeo.
- Memória: cada processo de trabalho da geração ocupa **735 a 742 MB** (15 processos, 4 h de execução; o número inclui páginas compartilhadas entre eles, então a soma exagera). Cada processo de busca do servidor de teste, 400 a 580 MB.

### 1.3 Três achados

**A trava com 9 simulações.** `choose_root_action` só aceita trocar a favorita da regra de bolso quando as duas opções comparadas têm 8 visitas ou mais cada (`_EVIDENCE_MIN_VISITS`, `engine.py:385`). Isso pede 16 simulações no mínimo, e a geração usa 9. Pelo código, o lance jogado é sempre a favorita; quando duas ou mais opções empatam na nota da regra de bolso, a busca escolhe entre elas (mais visitas, depois melhor nota). Medido nas 2 rodadas: das 91 decisões com escolha, **em 91 o lance ficou entre as favoritas, 53 tinham favorita única (a busca não mudou nada) e 38 tinham empate (a busca desempatou)**; outras 37 raízes tinham uma opção só. O alvo de jogada gravado é o lance jogado e o alvo de valor é o vencedor da partida, então nas 53 decisões nada do que as simulações calcularam é usado. Isso é 58% das simulações e cerca de metade do tempo da partida. A amostra é uma partida; a regra vem do código e vale para todas.

**A rede é 7% hoje e deve virar o gargalo no Rust.** No Python o motor e a regra de bolso dominam. São exatamente as peças que o Rust acelera mais. A conta da rede não encolhe sozinha: são ~150 milhões de multiplicações por avaliação (**estimativa**, pelas larguras do modelo), 85% delas nas ligações fixas do tabuleiro. Por isso a fatia da rede começa junto com as outras e mede cedo (seção 4).

**Memória.** No Python, um único processo de busca ocupa 400 a 580 MB e o bot ao vivo usa 14 por decisão; no Pi de 1 GB isso não roda. No Rust a busca são threads que dividem os dados fixos, e a seção 4.4 dá o orçamento.

## 2. O que portar e o que fica no Python

| Peça | Python de hoje | Destino | Motivo |
|---|---|---|---|
| Laço da partida e condução | `harness/game_runner.py`, `runtime/driver.py` | **Rust** | roda a cada lance; some o conserto de ids e a cópia do "desfazer" |
| Regra de bolso | `agents/heuristic_agent.py` (2.275 linhas) | **Rust** | joga por todos dentro das simulações: 32% do tempo |
| Ensaios da regra de bolso | `_play_out`, `_rehearse_defense`, `_skill_changes_nothing`, `_pick_closes_the_text`, `_upgrade_trial` | **Rust** | são cópias do estado mais avanço do motor, o que o Rust faz barato |
| Busca ISMCTS e a trava | `search/ismcts/engine.py`, `node.py`, `strategy.py`, `search/config.py` | **Rust** | 94% do tempo passa por ela |
| Sorteio do oculto | `runtime/determinize.py`, `goa2/domain/card_knowledge.py` | **Rust** | uma vez por simulação |
| Fronteira estável | `runtime/value_boundary.py`, `harness/value_boundaries.py` | **Rust** | define onde a folha para e quando sai linha de valor |
| Folha hybrid | `search/learned.py` (`HybridLeaf`) | **Rust** | uma vez por simulação |
| Nota de material (bot de referência) | `search/heuristic.py`, `search/public_consequence.py` | **Rust** | é a régua dos confrontos e o bot sem rede; conta exata, serve para conferir a busca sem a rede no meio |
| Tradução | `observation/*`, `schema/feature_schema.py` (parte `vectorize`), `batching.py` (formato das tabelas) | **Rust** | 10% hoje; roda na folha e em toda linha gravada |
| Tabelas da tradução | `schema/feature_schema.py`, `schema/vocabulary_v3.py` | **Python é a fonte; o Rust lê os JSON** | os `decision_schema.json` e `stable_value_schema.json` de cada modelo já trazem colunas, vocabulários e a receita do hash de texto |
| Conta da rede (inferência) | `gen1_model.py`, `model.py`, `gen1_runtime.py` | **Rust** | uma vez por simulação; ver seção 4 |
| Definição e treino da rede | `gen1_model.py`, `scripts/train_gen1_npz.py`, `training/native_losses.py`, `native_trainer.py` | **Python** | o treino fica em PyTorch (mapa); a arquitetura nasce lá |
| Gravação de partidas | `training/native_npz.py` (escrita) | **Rust** | a geração roda inteira no Rust |
| Leitura das partidas no treino | `training/native_npz.py` (leitura) | **Python** | não muda |
| Gerador (processos, retomar, partida ruim não derruba) | `scripts/gen1_selfplay_npz.py` | **Rust** | vira threads no mesmo processo |
| Confrontos (arena) | `scripts/gen1_arena.py`, `evaluation/arena*.py` | **Rust, depois da geração** | usa as mesmas peças; a conta estatística do resultado pode seguir em Python lendo o resultado |
| Bot do servidor ao vivo (prazo, vários processos) | `goa2/server/bot_factory.py`, `search/ismcts/root_parallel.py` | **Rust, com o servidor** | vira threads; some o `pickle` de ~90 ms |
| Busca guiada pela rede, sorteio por visitas | `LearnedSearchPolicy`, `PriorSamplingContinuationPolicy`, `VisitSamplingStrategy` | **não portar agora** | fora da produção desde 07/12 (perdeu da regra de bolso); entra quando uma rede pedir |
| Professor do degrau 3 | `training/move_value_teacher.py` | **não portar agora** | só entra se o degrau 2 mostrar que precisa (decisão de 04/12) |
| Pipeline antigo em JSON, valor compacto | `training/generation.py`, `dataset.py`, `indexed_dataset.py`, `native_recorder.py`, recibos, `search/compact_value.py` | **não portar** | o treino atual não usa (conferido em `train_gen1_npz.py`) |
| Página de status, scripts de análise | `runs/scripts/*` | **Python** | leem arquivos; o que cada um exige do `meta.json` é **não confirmado** |
| Gravadores da conferência | novos, em `tools/conferencia/` | **Python** | rodam o Python de referência, que é o juiz |

**O que mudou na referência desde a versão 1 (`dc95744` para `bd1adbe`).** Um commit de código, `6f73357` (07/12, achado da sessão do motor Rust): **a busca não simula a raiz que a regra de bolso já decidiu.** Com menos de 16 simulações (`2 × EVIDENCE_MIN_VISITS`) a trava nunca desfaz a favorita, então, quando a regra de bolso tem uma favorita só, `search(skip_settled_root=True)` devolve essa favorita sem rodar nenhuma simulação (`effective_iterations=0`, raiz com 0 visitas, `search/ismcts/engine.py`) e `ISMCTSStrategy(skip_settled_roots=True)` (`strategy.py`) pula o `choose_root_action` nesse caso e **recusa ligar a opção** com `evidence_z=None` ou com 16 simulações ou mais (`ValueError`). O gerador hybrid liga a opção e monta o alvo de jogada do lance jogado sem as visitas (`native_generation.py`, `_PlayedRootRecorder`). Medido por eles em duas partidas 3v3: 171 de 307 decisões decididas, 0 lances diferentes, tempo de busca de 1.156 s para 519 s. **Para o Rust:** a raiz decidida não é simulada (não há sorteio do oculto nem folha ali), então o laço da busca começa depois de calcular as notas da regra de bolso e olhar quantas favoritas há; o B8 reproduz a regra e a recusa. Os outros dois commits (`f6e69c6`, `bd1adbe`) só mexem em `docs/`; as regras (`src/goa2`) não mudaram. O B0 grava a busca neste commit, com as raízes decididas incluídas (visitas zero).

No código, o bot é o crate `bot/` (pacote `goa2-bot`), membro do workspace como o `server/`, e **só depende do motor** (`goa2`, mais `serde_json` para a lista de lances; `cargo tree -p goa2-bot` não traz tokio, axum nem hyper). Foi a decisão do B2 (09/12): separar do crate do motor deixa o motor sem nada do bot e obriga o bot a usar só o que o motor deixa público, que é o que o M4 pede; o perfil de release já usa `lto = "fat"`, que inlina através do crate.

## 3. Como conferir cada peça contra o Python

O estilo é o da conferência de regras: o Python grava, o Rust refaz e compara, decisão a decisão.

**O material já existe no formato de produção, e desde o B0 (09/12) está versionado.** Desde 04/12 cada partida gerada guarda a semente, a lista de lances (`moves` no `meta.json`) e os tensores de cada linha. O gerador de produção aceita todo herói e as mesas 1v1, 2v2 e 3v3 (a versão 1 só tinha Arien × Brogan, os dois que o Rust tinha). O B0 gravou, com o `bd1adbe`, 10 partidas da regra de bolso, 5 da busca com a rede e 5 da busca com a nota de material, os 32 heróis, 1v1 a 3v3, em `tests/fixtures/bot/` (seção 3.7). As partidas 2v2 e 3v3 já gravadas em `runs/` (h3, d2b) continuam servindo só para a tradução, e só as feitas com as mesmas regras e a mesma regra de bolso do commit conferido.

| Peça | Igualdade exigida | O Python grava | O Rust faz |
|---|---|---|---|
| Ordem das ofertas | idêntica | a ordem crua das opções de cada pedido | compara sem ordenar |
| Regra de bolso | notas e lances idênticos | por decisão: nota de cada opção, lance, quantos sorteios foram gastos | recalcula as notas; depois joga sozinha a partida inteira |
| Tradução | tensores idênticos, bit a bit | as linhas `.npz` da partida | refaz os lances, traduz cada linha e compara |
| Rede | nota igual até 1e-5 | entradas e saídas do PyTorch | roda a conta nas mesmas entradas |
| Busca | visitas, somas e lance idênticos | por decisão: sugestões, visitas, soma e soma dos quadrados de cada opção, lance; as notas das folhas, em ordem | busca com a mesma semente, com folha de material e com "folha gravada" |
| Geração inteira | estatística, mais o portão que já existe | — | mesmas medidas nos dois lados |

### 3.1 Antes de tudo: a ordem das ofertas

A conferência de regras de hoje ordena as opções antes de comparar (`tools/conferencia/trace_games.py:228`, `tests/trace.rs:177`), para a ordem interna do Python não contar. O bot depende da ordem: a regra de bolso desempata pela ordem da lista em quase todo tipo de pedido (`heuristic_agent.py:854`), a tradução entrega os candidatos na ordem do motor (`decision_encoder.py:294`) e a trava desempata pela ordem de quem chamou. Então o motor Rust tem de oferecer as opções **na mesma ordem** do Python, e a conferência de regras passa a comparar a ordem crua.

Dois dados para o ticket 12 (ordem dos conjuntos): a mesma partida 2v2 de 3 rodadas da regra de bolso deu lances e tensores idênticos com `PYTHONHASHSEED=0` e `=12345`; e a geração de produção roda **sem** definir a variável (lido em `/proc/<pid>/environ`). Na parte do bot não achei ordem de conjunto vazando para o resultado. É uma partida; o motor não foi auditado para isso.

### 3.2 Regra de bolso: mesmas notas e mesmos lances

É determinística: dado o estado, o pedido e o gerador de sorteio, a resposta é uma só. Os sorteios dela (`heuristic_agent.py:148`): um número por carta da mão em toda escolha de carta, desempate em escolha de unidade, número e cor, "1 em 4" nos modos de "escolha um", e a carta do upgrade. O gerador vive a partida inteira, então repetir os lances exige o gerador do Python (Mersenne Twister, que o `src/py.rs` já imita para a criação da partida) e **a mesma ordem de sorteios, inclusive os que não decidem nada**.

Dois modos de teste, como nos pontos de retomada:
1. **Guiado:** o Rust segue os lances gravados e, em cada decisão, compara a nota que deu a cada opção com a nota gravada. Um erro aparece na decisão em que nasce, com a carta e o herói.
2. **Solto:** o Rust joga a partida inteira sozinho a partir da semente, e a lista de lances tem de sair igual à do Python. Prova também a ordem dos sorteios.

As notas são somas de constantes pequenas em `float` de 64 bits; feitas na mesma ordem, saem iguais bit a bit. O gravador confere peças internas à parte: carta aberta ou fechada (`_text_open`), resultado do ensaio de defesa, notas do ensaio de upgrade (essas já vão no lance, 5º item).

Cuidado na gravação: a regra de bolso guarda, por id de efeito e para o processo inteiro, três respostas sobre a receita da carta (`_TARGET_RULE_EFFECTS`, `_COPY_EFFECTS`, `_PLAIN_TEXT_EFFECTS`, `heuristic_agent.py:1475`). Se a receita de algum efeito variar com o estado, o resultado depende das partidas anteriores do processo. Que algum efeito varie é **não confirmado**. O gravador limpa esses três no começo de cada partida (`--sem-limpar` não limpa), e **o B0 mediu a diferença: as 10 partidas (32 heróis) saíram byte a byte iguais com e sem a limpeza** (só o campo `limpa_caches` do cabeçalho muda). A produção não limpa e roda várias partidas por processo, então o Rust, que cria o agente de cada partida do zero, reproduz o mesmo resultado; se um dia um herói novo variar, a diferença aparece nesse par de gravações.

### 3.3 Tradução: mesmos tensores, bit a bit

É possível, e é o que proponho exigir. A tradução não usa `hash()` do Python nem ordem de conjunto, o vocabulário é lista congelada e não há normalização: todo número vai direto. As contas com vírgula são quatro (média de nível e de moedas do time, vantagem na zona de batalha, progresso na faixa e a norma do hash de texto), feitas em 64 bits e convertidas para 32; divisão e raiz quadrada dão o mesmo resultado nos dois lados. O hash de texto é blake2b com a receita escrita no esquema do modelo.

O teste refaz a partida pela lista de lances, traduz cada raiz e cada fronteira e compara com a linha gravada, array por array. O que mais deve dar diferença não é a tradução em si, e sim o que vem antes: a visão por jogador (`goa2/domain/views.py:25`, 694 linhas, a mesma do frontend), a topologia e os números do pedido. Diferença ali é diferença de motor, e a mensagem do teste aponta o campo.

Peças com teste próprio, sem motor: o hash de texto para todos os ids de ação; os índices de vocabulário lidos do JSON; a ordenação de peças e ligações (ordem de texto por bytes); a numeração das cartas viradas.

**Feito no B4 (09/12).** `bot/src/tensor/` (3.700 linhas, sem biblioteca nova): `schema.rs` lê os dois esquemas do modelo (`decision_schema.json` e `stable_value_schema.json`, copiados para `tests/fixtures/rede/`; os digests batem com o `manifest.json` e com os da rede, e os 34 heróis têm índice no vocabulário), `blake2b.rs` e `hash.rs` (o hash de texto à mão, com cache de vetores por texto e por coluna, no máximo 4.096 por coluna), `canon.rs` (o JSON canônico que numera as cartas viradas), `kinds.rs` e `plan.rs` (cada tipo de peça, ligação e candidato vira um plano com as colunas do esquema em ordem: o código preenche posições tipadas e o esquema diz onde cada valor cai), `map.rs` (o que o mapa fixa, montado uma vez por mapa: ordem de texto das casas, zonas e faixas, as linhas das casas e as ligações do tabuleiro), `translate.rs` (visão do jogador para grafo), `decision.rs` (candidatos e contexto da decisão, e a tradução da fronteira de valor), `boundary.rs` (a fronteira estável, achada com o gancho `process_stack_until` do B2 sem pausar a partida) e `row.rs` (as tabelas viram os arrays do `.npz`, na ordem de chaves do Python). **A visão do jogador é a do `src/domain/view.rs`** (a mesma do frontend): o B4 não tem regra de visibilidade própria, só tornou públicas 10 funções dela, para o B7 (o sorteio do oculto) a reaproveitar sem duplicar. A topologia sem peças (`are_connected_neutral`, em `engine/topology.rs`) é a do `automata_topology` do Python: vizinhança e linha reta num estado sem ocupantes nem imunidade.

**O que a conferência achou.** Uma diferença de motor, na primeira rodada: o Python marca as opções de um pedido `SELECT_CARD` de feitiço com `metadata["revealed_to_chooser"] = True` (`goa2/engine/steps/spells.py`, `_revealed_spell_options`: quem escolhe vê os feitiços preparados mesmo quando não são dele) e o tradutor só aceita uma carta escondida com essa marca; o `spell_request` do Rust não a tinha. Entrou como `OptionInfo::meta` (só no jogo ao vivo, como todo `OptionInfo`; o `SELECT_CARD` do frontend leva só os ids, então nada muda para o servidor). Nenhuma outra diferença, nos tensores nem nas contagens. O que parecia diferença nas partidas de busca era do teste e não da tradução: a busca grava toda raiz, a de opção única também, e a regra de bolso só grava a partir de 2 candidatos.

### 3.4 Rede: mesma nota, com tolerância

Bit a bit não dá: a ordem das somas muda o último bit, e isso vale para qualquer forma de rodar a rede fora do PyTorch. O teste roda a conta do Rust sobre as entradas gravadas (as próprias linhas `.npz`) e exige diferença de até 1e-5 contra a saída do PyTorch, nas duas cabeças. A nota entra na busca só como média de simulações; ela só muda um lance quando duas opções empatadas na regra de bolso ficam com notas quase iguais.

**Feito no B5 (09/12), com um ajuste na régua da tolerância.** `bot/tests/net.rs` roda as 536 linhas de `rede.json` (320 de jogada com 2.268 candidatos e 216 de valor, 1v1, 2v2 e 3v3) sobre os pesos exportados. A tolerância **absoluta** de 1e-5 não cabe nas notas de jogada: elas vão até -99, onde um `float32` anda de 7,6e-6 em 7,6e-6, e nas mesmas linhas o próprio PyTorch erra até 3,7e-5 contra a mesma conta em `float64` (o Rust erra até 4,7e-5; erro médio 4,7e-6 e 6,4e-6). O teste usa então a diferença escalada, `|a - b| / max(1, |b|)` (absoluta até 1, relativa daí em diante, o `allclose` do numpy com `atol = rtol`), com o mesmo limite de 1e-5: **maior diferença 8,9e-6 na jogada (4,2e-5 em valor absoluto, sobre uma nota de -24,8) e 7,7e-7 no valor**, nas duas contas (a portátil e a com AVX2, que dão os mesmos bits). A margem é pequena mas determinística (a conta só soma na ordem do código, sem FMA), e mudar a ordem das somas exige repetir a conferência. Para a busca, 4e-5 numa nota de jogada de -25 é irrelevante; o valor, que é o que a busca hybrid usa, fica abaixo de 1e-6. A mutação de sanidade (um peso trocado numa cópia do arquivo, com o CRC refeito) faz o teste falhar na jogada, e o tensor inteiro de cada parte da rede mudado em 0,01 faz falhar a cabeça que usa essa parte.

### 3.5 Busca: determinística, com o sorteio do Python

A busca recria o gerador a cada decisão com a semente do time (`engine.py:2262`) e gasta sorteios no sorteio do oculto e na descida da árvore (`node.py:99`). Com o mesmo gerador, a mesma ordem de sorteios e a regra de bolso já conferida, ela é repetível. Três provas, da mais exata para a mais larga:

1. **Com a nota de material** (bot de referência, sem rede): visitas, somas e lance de cada decisão têm de bater com o Python. Não há rede para introduzir ruído.
2. **Com folha gravada** (hybrid): o Python grava a nota que a rede deu em cada folha, em ordem; o Rust, em modo de conferência, usa essas notas no lugar da rede dele. Tem de bater tudo: é a prova da folha hybrid (fronteira, cópia, regra de bolso até a fronteira) sem depender do último bit da rede.
3. **Com a rede do Rust:** a partida inteira deve sair igual à do Python, salvo empate apertado. Conta-se em quantas decisões o lance difere e olha-se cada uma: só é aceitável a diferença em que as notas das opções empatadas diferem menos que a tolerância da rede.

`sqrt` dá o mesmo resultado em qualquer máquina; `log` (da fórmula de exploração) vem da biblioteca do sistema, igual para Python e Rust no mesmo PC e possivelmente diferente no Mac. As provas 1 e 2 valem no PC; no Mac e no Pi vale a 3.

O bot do servidor usa prazo de relógio e vários processos, então não é repetível nem no Python. Conferência só por número fixo de simulações.

### 3.6 Geração inteira

- O portão que já existe: o gerador novo contra a regra de bolso pura, pelo menos 30 de 60.
- As mesmas medidas da página de status nos dois lados, em algumas centenas de partidas com as mesmas sementes: vitórias de vermelho e azul, rodadas por partida, linhas por partida, fração de decisões em que o lance é a favorita única.
- Uma partida escrita pelo Rust carregada pelo `NpzGame` do Python, com um passo de treino rodando sobre ela.

### 3.7 O material do B0 (09/12)

Tudo em `tests/fixtures/bot/`, gravado pelo caminho de produção do gerador (`gen1_selfplay_npz._play`) com os gravadores de `tools/conferencia/bot/`, **sem editar a referência**: o que instrumenta é trocado no processo do gravador (monkeypatch) e os sorteios são contados por uma subclasse de `random.Random`. **Juiz:** o `bd1adbe`, o HEAD do worktree da referência na hora da gravação, escrito em `ref.commit` de todo arquivo (`tests/bot_fixtures.rs` confere que é um só). O worktree andou de `f6e69c6` para `bd1adbe` durante o trabalho (só `docs/`), então tudo foi gravado de novo no `bd1adbe`. Só CPU, `PYTHONHASHSEED=0`, Python 3.14.10, torch 2.14.0 (1 thread), numpy 2.5.2. Os números de ponto flutuante vão como 16 dígitos hexadecimais (os bits do `float64`; 8 para o `float32` da rede), porque o `serde_json` sem `float_roundtrip` pode errar 1 ULP ao ler um decimal.

| Arquivo | O que tem | Partidas e linhas | Prova do desenho |
|---|---|---|---|
| `sorteios.json` | 10.880 chamadas misturadas de `random.Random` do CPython 3.14 (37 sementes: inteiros de 0 a mais de 256 bits, negativos, as sementes de 256 bits de produção, texto e bytes) com a posição em palavras de 32 bits | 37 sementes | B1; `src/py.rs` |
| `regra-de-bolso.jsonl.gz` | por decisão: o pedido (`to_dict()`) e as opções **na ordem crua**, a nota de cada opção onde a regra de bolso dá nota (`null` onde não), a resposta, as palavras que o sorteio do agente gastou (antes e depois), o CRC do estado, e as respostas internas de `_text_open` e do ensaio de defesa; por partida: sementes e palavras de cada agente | 16 partidas (8 de 1v1, 5 de 2v2, 3 de 3v3; 4 até o fim), 3.957 decisões (821 de planejamento e 3.136 de pedido), os 13 tipos de pedido do motor e o planejamento (o `CONFIRM_PASSIVE` só abre no nível 8: vem de duas 1v1 inteiras achadas por varredura, ver "Provas do B3") | 3.1 e 3.2 |
| `busca-rede.jsonl.gz` | por decisão de busca: as opções na ordem do motor, a sugestão (prior) da regra de bolso para cada uma, visitas, soma e soma dos quadrados do filho de cada opção e da raiz, o filho mais robusto, o lance depois da trava, a causa de a busca nem rodar (`singleton` ou `settled`), e por simulação as palavras do sorteio da busca, a opção descida, o valor e as notas das folhas na ordem pedida (com as palavras que a regra de bolso gastou até a fronteira); `seeds` de 256 bits de cada lado | 5 partidas, 371 decisões (357 de busca; 1.268 simulações e notas de folha) | 3.5, provas 2 e 3 (a rede do Python no meio; vale também como "folha gravada") |
| `busca-material.jsonl.gz` | o mesmo, com a nota de material (`HeuristicLeafEvaluator`, `tanh(material/5)`) no lugar da rede | 5 partidas, 317 decisões (307 de busca; 1.828 simulações) | 3.5, prova 1 |
| `oculto-jogos.jsonl.gz` | por chamada do `determinize`: o herói da perspectiva, a semente do gerador, as palavras gastas antes e depois, e o que o sorteio deixou em cada outro herói (mão, descarte, vagas jogadas, carta da vez, segunda carta, estado de cada carta do baralho, listas de confirmação), o caminho das hipóteses que cada herói tomou e, nas chamadas especiais, `force` (caminho de reserva forçado) ou `prep` (herói de duas cartas que já avisou "terminei") | 25 partidas (as 16 da regra de bolso, todas as decisões de planejamento; as 9 do bot aleatório até o fim, uma em cada seis), 4.879 chamadas | 3.5, B7 |
| `oculto-busca.jsonl.gz` | o mesmo, de cada chamada que a busca de verdade faz (`engine._simulate`), na semente de 256 bits e na posição em que a busca estava; fora do planejamento só a posição | as 5 partidas da busca com a nota de material, 1.828 chamadas (672 no planejamento) | 3.5, B7 |
| `rede.json` | a saída do PyTorch (CPU, float32) nas duas cabeças: a nota de cada candidato (a máscara dos válidos) e o valor de uma amostra de linhas dos `.npz` guardados; tolerância 1e-5 | 536 linhas de 9 partidas (320 de jogada, 216 de valor) | 3.4 |
| `traducao.json.gz` | o que o Python de produção calcula sem partida, para o B4: BLAKE2b (16 vetores), hash de texto de 369 textos, JSON canônico, 175 índices de vocabulário, a numeração das cartas viradas (do `_GraphBuilder._cards`) e a ordem de casas, zonas e faixas de cada mapa embutido | 369 textos, 12 casos, 175 índices, 2 cenários de cartas, 6 mapas | 3.3 e 3.7 |
| `train/<partida>/meta.json`, `*.npz` | o que o gerador grava: `meta.json` (lances, vencedor, sementes, contagens) sempre; os `.npz` (as linhas de jogada e de valor) nas partidas marcadas no gravador | 26 pastas, 46 `.npz` em 9 delas | 3.3 e B6 |

**Mesas.** 1v1, 2v2 e 3v3, os 32 heróis (os 8 pedidos estão: Razzle, Min, NebKher, Gydion, Emmitt, Tali, Dodger e Mortimer), no `forgotten_island` (o único mapa que o gerador de produção joga: `gen1_selfplay_npz.py:113`) e uma partida de regra de bolso no `magma_and_ice`, que o bot do servidor ao vivo também joga. Tipo `LONG`. As partidas são cortadas em 3 rodadas (`max_rounds=3`; o gerador de produção descartaria uma partida cortada, o gravador a publica com `winner: null` e `partial: true`) para caber no git; **duas** partidas da regra de bolso vão até o fim (1v1 Arien × Brogan e 2v2 Min, Emmitt, Dodger e Mortimer), com vencedor e fim de partida. As da busca têm de 2 a 3 rodadas e 9 simulações (o valor de produção), mais uma de 16 e (só com material) uma de 32, em que a trava (8 visitas por opção) e a recusa de `skip_settled_roots` (16 simulações ou mais) agem.

**Do que a busca nem roda.** Nas 4 partidas de 9 simulações com a rede, **de 326 decisões de busca, 226 (69%) saíram sem simulação**: 96 com uma opção só (`singleton`) e 130 com favorita única da regra de bolso (`settled`, o `6f73357`); na de 16 simulações, 8 de 31 (só as de opção única, porque a opção é desligada). O B8 reproduz as duas causas.

**Reprodutível.** Gravações independentes deram o mesmo conteúdo, byte a byte depois de descomprimir (regra de bolso 4, busca com a rede 3, com material 2, na ordem em que o B0 as fez; a regravação de `regravar_bot.sh` é a última de cada) (o gzip leva o nome do arquivo no cabeçalho; os `.npz` são reempacotados com data fixa e `compresslevel=9`). Com `PYTHONHASHSEED=12345` (`BOT_B0_HASHSEED_LIVRE=1`) saiu igual na regra de bolso (10 partidas) e na busca com a rede (2 partidas): **a gravação não depende do hash de texto**, o que confirma o dado do ticket 12 da seção 3.1. Os agentes da busca e da regra de bolso não usam `numpy` nem `torch` para decidir: todo sorteio de decisão sai de `random.Random` (a busca recria o dela a cada decisão com a semente de 256 bits; os da regra de bolso duram a partida); o `torch` só entra na conta da rede. **Limpar os três caches da regra de bolso** (`_TARGET_RULE_EFFECTS`, `_COPY_EFFECTS`, `_PLAIN_TEXT_EFFECTS`) a cada partida **não mudou nada** nas 10 partidas cortadas (`--sem-limpar` dá o mesmo arquivo, só o campo `limpa_caches` do cabeçalho difere).

**O gravador não muda o jogo.** A régua abaixo joga de novo as mesmas partidas, sem gancho nenhum, e a lista de lances sai igual à gravada em todas.

**A régua do Python** (uma partida por vez num núcleo, `taskset -c <n>`, `nice -n 19`, sem nenhum gancho, pelo caminho de produção; "decisões" são as aplicadas, o `moves` do `meta.json`; a máquina estava com a geração de produção nas cpus 0-3 e 8-11 e carga média perto de 18: **ordem de grandeza**, não valor para conferir). `tools/conferencia/bot/regua.py`:

| Tipo de partida | Mesa | Partida | Decisões | Segundos | ms por decisão | Lances iguais aos gravados |
|---|---|---|---|---|---|---|
| regra de bolso, `--heuristic` | 1v1 | arien-brogan | 101 | 11.6 | 115 | sim |
| regra de bolso, `--heuristic` | 1v1 | arien-brogan-completa | 307 | 21.3 | 69 | sim |
| regra de bolso, `--heuristic` | 1v1 | gydion-tali | 115 | 13.0 | 113 | sim |
| regra de bolso, `--heuristic` | 1v1 | razzle-nebkher | 135 | 15.5 | 115 | sim |
| regra de bolso, `--heuristic` | 2v2 | cutter-swift-silverarrow-ignatia | 217 | 30.5 | 141 | sim |
| regra de bolso, `--heuristic` | 2v2 | magma-wasp-sabina-garrus-whisper | 211 | 40.1 | 190 | sim |
| regra de bolso, `--heuristic` | 2v2 | min-emmitt-dodger-mortimer | 235 | 40.5 | 172 | sim |
| regra de bolso, `--heuristic` | 2v2 | min-emmitt-dodger-mortimer-completa | 465 | 57.9 | 124 | sim |
| regra de bolso, `--heuristic` | 2v2 | snorri-hanu-wuk-xargatha | 219 | 24.6 | 113 | sim |
| regra de bolso, `--heuristic` | 3v3 | dodger-mortimer-ursafar-trinkets-misa-bain | 350 | 69.0 | 197 | sim |
| regra de bolso, `--heuristic` | 3v3 | mrak-widget-brynn-rowenna-takahide-tigerclaw | 340 | 75.0 | 221 | sim |
| regra de bolso, `--heuristic` | 3v3 | razzle-min-gydion-nebkher-tali-emmitt | 350 | 77.3 | 221 | sim |
| hybrid com a rede, 9 simulações | 1v1 | arien-brogan-n9 | 62 | 35.9 | 578 | sim |
| hybrid com a rede, 16 simulações | 1v1 | gydion-tali-n16 | 33 | 132.0 | 4001 | sim |
| hybrid com a rede, 9 simulações | 1v1 | razzle-nebkher-n9 | 91 | 73.7 | 810 | sim |
| hybrid com a rede, 9 simulações | 2v2 | min-emmitt-dodger-mortimer-n9 | 73 | 177.8 | 2436 | sim |
| hybrid com a rede, 9 simulações | 3v3 | razzle-min-gydion-nebkher-tali-emmitt-n9 | 112 | 374.9 | 3347 | sim |
| hybrid com a nota de material, 9 simulações | 1v1 | arien-brogan-n9 | 68 | 35.5 | 523 | sim |
| hybrid com a nota de material, 16 simulações | 1v1 | gydion-tali-n16 | 35 | 101.9 | 2912 | sim |
| hybrid com a nota de material, 32 simulações | 1v1 | razzle-nebkher-n32 | 35 | 207.0 | 5915 | sim |
| hybrid com a nota de material, 9 simulações | 2v2 | min-emmitt-dodger-mortimer-n9 | 70 | 154.8 | 2212 | sim |
| hybrid com a nota de material, 9 simulações | 3v3 | razzle-min-gydion-nebkher-tali-emmitt-n9 | 109 | 296.2 | 2717 | sim |

Em resumo, **ms por decisão aplicada, por mesa** (a conta soma todas as decisões da partida, também as que a busca nem simulou, por isso é uma média que muda com a fração decidida pela regra de bolso):

| | 1v1 | 2v2 | 3v3 |
|---|---|---|---|
| regra de bolso (`--heuristic`) | 93 ms (4 partidas) | 144 ms (5) | 213 ms (3) |
| hybrid com a rede, 9 simulações | 716 ms (2) | 2.436 ms (1) | 3.347 ms (1) |
| hybrid com a nota de material, 9 simulações | 523 ms (1) | 2.212 ms (1) | 2.717 ms (1) |
| hybrid com a rede, 16 simulações | 4.001 ms (1) | | |
| hybrid com a nota de material, 16 / 32 simulações | 2.912 / 5.915 ms (1 cada) | | |

A nota de material custa de 81% (3v3) a 91% (2v2) do que custa a partida com a rede nas mesas iguais (são partidas diferentes: a folha muda os lances), então **no Python a rede não domina o tempo**, o que bate com a seção 1.2 (rede ~7%). O custo por decisão cresce com a mesa: o 3v3 custa de 4 a 5 vezes o 1v1 nas duas folhas. As duas partidas da regra de bolso até o fim (307 decisões em 21 s no 1v1, 69 ms cada; 465 em 58 s no 2v2, 125 ms cada) saem mais baratas por decisão que as cortadas em 3 rodadas (115 e 172 ms), e por isso a média acima mistura os dois tamanhos de partida: use a coluna da partida, não só a média.

**O bot aleatório (B2, 09/12).** `tools/conferencia/bot/gravar_aleatorio.py` (no `regravar_bot.sh`) joga pelo caminho de produção (`run_game`, o `RandomAgent` semeado como a fábrica da geração, `semente * 16 + índice`, e o gravador de lances da produção; nada da referência é editado) 9 partidas e grava `aleatorio.jsonl.gz` (cabeçalho com o `bd1adbe`; por partida as sementes e as palavras de 32 bits que cada gerador gastou) e os 9 `train/09700NN-<N>v<N>-aleatorio/meta.json`. **Até o fim:** o `max_rounds` de 40 da produção corta quase toda partida aleatória (elas duram de 23 a 61 rodadas), então o gravador usa 200 e as 9 acabam em `game_over`. 1v1, 2v2 e 3v3 (3 de cada), 27 dos 32 heróis, os dois tipos de partida e 3 mapas, 19.447 lances (354 rodadas), 7 vitórias do azul e 2 do vermelho. A pasta `tests/fixtures/bot/` foi de 10 para 11 MB (teto de 15). Regravar dá o mesmo conteúdo (conferido depois da última mudança no gravador).

| Partida | Mapa, tipo | Rodadas | Lances | Vencedor |
|---|---|---|---|---|
| a-1v1-arien-brogan | forgotten_island, LONG | 52 | 1.449 | azul |
| a-1v1-razzle-gydion | forgotten_island, LONG | 44 | 1.289 | azul |
| a-1v1-emmitt-cutter | vexing_cliffs_v2, QUICK | 42 | 1.340 | azul |
| a-2v2-min-hanu-trinkets-wuk | forgotten_island, LONG | 42 | 2.654 | azul |
| a-2v2-wasp-sabina-garrus-whisper | magma_and_ice, LONG | 61 | 3.492 | vermelho |
| a-2v2-tali-xargatha-snorri-misa | forgotten_island, QUICK | 35 | 2.095 | vermelho |
| a-3v3-razzle-min-gydion-nebkher-tali-emmitt | forgotten_island, LONG | 23 | 2.142 | azul |
| a-3v3-dodger-mortimer-ursafar-trinkets-misa-bain | forgotten_island, QUICK | 26 | 2.392 | azul |
| a-3v3-hanu-cutter-brynn-rowenna-takahide-tigerclaw | forgotten_island, LONG | 29 | 2.594 | azul |

**Provas do B2** (`cargo test --release -p goa2-bot`):
- **O bot aleatório sai igual** (`tests/random.rs`): o Rust cria cada partida **só pela semente**, joga com o `RandomBot` e a lista de lances é a do Python, lance a lance, nas 9 partidas; também saem iguais o vencedor, as rodadas, os turnos e **a posição de cada gerador** (as palavras de 32 bits gastas por herói: 38.146 no total), o que prova a ordem dos sorteios e não só o resultado.
- **M1** (`tests/m1.rs`): as 26 partidas do B0 (16 da regra de bolso, 5 da busca com a rede e 5 com material; eram 22 até o B3) refeitas pelo condutor seguindo os lances gravados; a cada decisão (3.957 + 371 + 317) as opções em ordem crua do motor (a mão do planejamento e a oferta de `UPGRADE_PHASE` incluídas) são as gravadas, e os lances, o fim e as rodadas também. Trocar de lugar as duas primeiras opções de uma decisão gravada faz o teste falhar, com a decisão e as duas listas.
- **M2** (`tests/stop.rs`): em cada decisão de 19 partidas (as 16 da regra de bolso e 3 do bot aleatório, 10.202 decisões; eram 15 e 9.290 até o B3) o lance é aplicado numa cópia do estado parando antes de **todo** passo (44.983 passos um a um) e parando antes de cada `ResolveCombat` e `ConfirmResolution` (4.966 paradas, com o passo conferido no topo e nenhum pedido em aberto); o estado inteiro, comparado pelo `Debug`, é o do condutor na decisão seguinte e no fim da partida. Perder o passo da parada (um `pop` a mais) faz o teste falhar na decisão 3.

**Régua do bot aleatório** (um núcleo, cpu 5, `nice 19`, a máquina com a geração de produção nas cpus 0-3 e 8-11 e carga média de 13 a 15: **ordem de grandeza**; o PC x86_64, o Pi e o Mac ficam para o B10). Rust: `bot/examples/regua.rs`, 10 s em volta das 9 partidas, **cria a partida, joga e guarda os lances** (a conferência com o Python vem antes e fora do tempo). Python: `tools/conferencia/bot/regua.py --grupo aleatorio`, 3 passadas das mesmas 9 partidas pelo caminho de produção (com o gravador de lances da produção, sem o contador de sorteios); os lances saíram iguais aos gravados nas 27. Mesmas sementes, mesmas partidas.

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| partidas por segundo | 0,40 | 193 (181 a 195 em 4 medidas) | 480 |
| rodadas por segundo | 15,8 | 7.590 | 480 |
| lances por segundo | 867 (1,15 ms por lance) | 416.500 (2,4 µs por lance) | 480 |
| 1v1 (1.359 lances por partida) | 1,64 s | 4,56 ms | 360 |
| 2v2 (2.747 lances por partida) | 3,05 s | 5,00 ms | 610 |
| 3v3 (2.376 lances por partida) | 2,79 s | 5,98 ms | 470 |
| pico de memória | não medido | 9,1 MB (`VmHWM`, com os lances do Python da conferência na memória); **5,3 MB** só jogando (`--sem-conferir`, de 3,6 MB antes da primeira partida: os heróis e mapas embutidos) | |

Criar a partida custa 0,49 ms (9% do tempo). Guardar a lista de lances não custa nada que se veja (192,6 sem a lista, 192,8 com ela). O número de lances por partida muda com os heróis (as 2v2 duram mais rodadas), então a comparação por mesa vale pela coluna "Rust ÷ Python" de cada partida, não pela média entre mesas. **O que a régua diz:** a geração das partidas aleatórias deixa de pesar (uma partida em 5 ms contra 2 s); o custo da produção vem da regra de bolso e da busca (seções 1.2 e 8), que são o B3 e o B8.

**O planejamento da regra de bolso no Rust (B3a, 09/12).** `bot/src/thumb.rs` (`Thumb`: `choose_planning`, `score_card`, `card_actions`; um gerador `PyRandom` por herói com a semente da produção, `semente * 16 + índice`), `text.rs` (a leitura do texto das cartas: `_text_open` e o que ele chama), `dodge.rs` e `knowledge.rs` (o risco de esquiva e o conhecimento público do baralho inimigo). As três tabelas por efeito do Python, que crescem sem teto, viram três vetores com uma entrada por carta da partida; o reconhecimento de texto por classe e por frase virou o tipo do passo e a chave do contexto. **Provas** (`cargo test --release -p goa2-bot --test guided`, o modo guiado da seção 3.2):

- **Regra de bolso, 629 decisões de planejamento nas 12 partidas do B3a (821 nas 16 de hoje, 2.797 notas, todas iguais):** as 2.141 notas de carta batem com as do Python nos 64 bits do `f64`; a carta escolhida é a mesma nas 629; o gerador do herói termina cada decisão na mesma posição (as palavras de 32 bits: um `random()` por carta da mão, mesmo quando a nota já decidiu); e as respostas de `_text_open` (as de dentro de outra incluídas, na ordem em que o Python as deu) são as gravadas. No B3a o teste levava o gerador à posição gravada antes de cada decisão (`Thumb::advance_to`); no B3 as respostas a pedidos sorteiam e o teste só confere a posição.
- **O agente do servidor ao vivo** (`exact_cards=True`, `server/bot_factory.py:95`: pergunta ao menu de ação do motor o que cada carta oferece; o gerador de produção não o usa, por isso o B0 não o gravava): o gravador ganhou um agente de sombra que pontua a mesma mão sobre o mesmo estado (`scores_exatas`; em 56 das 629 decisões as notas diferem das rápidas) e o Rust bate nas 2.141. O arquivo regravado só ganhou `scores_exatas` e `sondas`: o resto, os `meta.json` e os `.npz` saíram iguais aos versionados.
- **As consultas de herói do texto** (`_enraged` da Ursafar, `_rune_active` do Snorri) gravadas em toda decisão desses dois heróis (`sondas`), não só onde a leitura do texto chega a elas: 53 consultas, todas iguais, 39 verdadeiras e 14 falsas.
- **Busca com a nota de material (5 partidas):** o prior da busca é o softmax das notas (`_normalize_weights`): 72 decisões de planejamento, 244 priors, iguais nos 64 bits. A soma é a do `sum()` do CPython 3.12 em diante, **compensada** (Neumaier, `py::float_sum`): a soma ingênua da esquerda para a direita errava o último bit de 42 dos 244. **Com a rede (5 partidas):** o prior é o da rede, sem nota da regra de bolso para conferir; o Rust só pontua as 80 mãos (278 cartas) e cada nota tem de ser um número.
- **O teste enxerga:** trocar o desempate `nextafter` pela nota crua derruba 975 das 2.141 notas, 91 das 629 escolhas e 185 dos 244 priors.
- **Cobertura dos caminhos de cada herói** (contada pelo próprio `Thumb`, `track_coverage`). As listas fixas por id (`_LIVE_OPENING_CARD_IDS`, 4 cartas; `_PIECE_CARDS`, 4; `_ENEMY_CONDITION_SKILLS`, 22) aparecem nas partidas em 4, 4 e 9 cartas, e as listas inteiras são conferidas à parte por testes de unidade contra a transcrição da lista do Python (cada id da lista é uma carta dos dados). O que as partidas exercitam: 66 escolas de feitiço, 22 habilidades que não mudam nada (`_skill_changes_nothing`), 4 Reload!, 13 ataques de uma peça que não é o herói (Razzle), 148 alvos com risco de esquiva calculado (88 com risco) e 27 sem baralho que o público sustente (Min, Dodger e Snorri). As duas consultas de herói só apareciam de um lado na leitura do texto (a Ursafar nunca enfurecida, o Snorri sempre com a runa acesa): as `sondas` cobrem os dois lados, por isso não foi preciso gravar uma partida a mais.

**Régua do planejamento** (um núcleo para cada lado, `nice 19`, a máquina com a geração de produção nas cpus 0-3 e 8-11 e carga média perto de 18: **ordem de grandeza**; o PC x86_64, o Pi e o Mac ficam para o B10). As mesmas 629 decisões das 12 partidas. Rust: `cargo test --release -p goa2-bot --test guided planning_ruler -- --ignored --nocapture` (cpu 4, 7 passadas; cronometra só o `plan_scored`, o motor entre as decisões fica de fora, sem o rastro nem a cobertura). Python: `tools/conferencia/bot/regua.py --grupo planejamento --passadas 3` (cpu 6; joga as 12 partidas pelo caminho de produção e cronometra só o `choose_planning` das decisões da partida: os planejamentos que o ensaio de upgrade joga numa cópia, ~18 por decisão, ficam à parte; os caches por efeito são esvaziados a cada partida, como o `Thumb` começa cada partida com as tabelas vazias).

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| decisões de planejamento por segundo | 265,5 (passadas: 311,5; 265,5; 179,1) | 75.441 (pior 47.946, melhor 77.100) | 284× (mediana; 242× contra a melhor passada do Python) |
| microssegundos por decisão | 3.766 | 13,3 | |

**O que a régua diz:** o planejamento deixa de pesar; a conta que dominava o tempo da regra de bolso no Python (cada carta lê o texto, pergunta alcance e calcula o risco de esquiva) custa 13 µs por decisão no Rust. O custo da regra de bolso inteira vem agora das respostas a pedidos e dos ensaios (parte 2 do B3). **O motor não piorou:** a régua de sempre do motor (`examples/regua.rs`, cpu 5, 3 alternâncias de 8 s entre o binário da `origin/main` e o do B3a) deu medianas de 880.291 contra 873.623 decisões/s; na `--mesa`, 526.025 contra 526.238 (o registro das cartas reveladas e a chave dos números do pedido ficam desligados no motor; `Game::tracks_reveals` só liga em `goa2_bot::create`).

**A regra de bolso inteira no Rust (B3, 09/12).** `bot/src/answer.rs` (`Thumb::choose_input`, `score_option` e tudo o que chamam, para os 13 tipos de pedido do motor, mais o upgrade) e `bot/src/rehearse.rs` (os ensaios: `_option_trials` e `_play_out`, `_piece_choice_score`, `_rehearsed_defense` e `_rehearse_defense`, `_upgrade_trial`), e `Thumb::pick_closes_the_text` em `text.rs`. O que o Python reconhece por texto virou tipo: a frase do pedido virou o `ReqKind` mais o passo do topo da pilha (`Step::ChooseActingPiece` é "qual peça faz a ação", `Step::MultiSelect` com `Key::ClearTargets` é a limpeza de fichas, `Step::CastSpell` é o feitiço a lançar), as chaves de metadado das opções (`type`, `value`, `defense_value`...) vêm de `Request::option_info` e `Request::context`. O único dicionário sem teto do arquivo que sobrava, `_BATTLE_DISTANCE_CACHE` (por nome de mapa e conjunto de zonas de batalha), virou `ZoneTable`: a distância de zona a zona, `zonas × zonas` bytes, calculada uma vez por partida; a zona de batalha é lida de `State::battle_zones` na hora (a tabela não depende dela). **Os ensaios rodam numa cópia do estado:** `State::clone`, `submit_input`, `process_stack_until` parando em `FinalizeHeroTurn` (a ação) ou em `ResolveCombat` (a defesa); os `UNIT_DEFEATED` saem dos eventos como dado (`Events::on()` só na cópia) e `Key::BlockSucceeded` é lido depois de resolver só o passo do combate. O estado vivo chega por referência, então nenhum ensaio escreve nele. O agente de dentro de um ensaio é o mesmo `Thumb` com a configuração trocada e uma cópia do gerador recém-semeado (o `HeuristicAgent(seed=0)` do Python); `Thumb::depth` diz que é ensaio, e então o rastro de leitura de texto, o de defesa e a cobertura não contam (o `internos` gravado é só o do agente de fora). O ensaio do upgrade joga as 2 rodadas seguintes com um `Thumb` à parte (semente 0, as tabelas por carta trocadas com as do de fora) pelo mesmo `play` do condutor.

**Provas do B3** (`cargo test --release -p goa2-bot --test guided --test free`):
- **Guiado, em cada decisão de pedido** (`the_rule_of_thumb_answers_match_the_recorded_ones`; 16 partidas, 3.136 decisões de pedido e 821 de planejamento): as **19.100 notas de opção** são as do Python nos 64 bits do `f64` (onde o Python não calculou nota, o Rust também não: a nota guardada é a primeira de cada opção), as 3.136 respostas são as gravadas, o gerador do herói está na mesma posição antes de cada decisão (3.957, o planejamento incluído) e depois (3.136, o sorteio que não decide nada também conta) e as respostas internas (`internos`: as leituras de texto e os **23 ensaios de defesa**, 15 deles bloqueando) são as mesmas; no upgrade, as notas do ensaio de cada carta oferecida também (148 decisões). Nada leva o gerador à posição gravada (o `Thumb::advance_to` saiu): um sorteio fora de ordem aparece na decisão onde nasce. Os pedidos, por tipo: `CHOOSE_ACTION` 1.505, `SELECT_HEX` 567, `SELECT_UNIT` 372, `SELECT_NUMBER` 155, `UPGRADE_PHASE` 148, `SELECT_CARD_OR_PASS` 106, `SELECT_UNIT_OR_TOKEN` 98, `SELECT_CARD` 57, `CHOOSE_RESPAWN` 32, `CHOOSE_RESPAWN_HEX` 32, `SELECT_OPTION` 29, `CHOOSE_ACTOR` 27 e `CONFIRM_PASSIVE` 8.
- **Solto** (`bot/tests/free.rs`, o critério de pronto do B3): o Rust joga as 16 partidas só pela semente, com `Thumb::new(&game, semente, Config::production())` e o condutor `play`, e a lista de lances (com as notas do ensaio anexadas ao lance de cada upgrade, como o gerador do Python as anexa) é a gravada, lance a lance até o fim: **3.957 lances**, 4 partidas até a vitória (mesmo vencedor e mesmas rodadas), 12 cortadas em 3 rodadas, e cada herói gastou as mesmas palavras do gerador.
- **Cobertura.** Nenhuma das 12 partidas do B0 trazia `CONFIRM_PASSIVE`: a passiva opcional é a da carta suprema, que só abre no nível 8, e as partidas cortadas em 3 rodadas não chegam lá. Uma varredura de partidas do Rust (a regra de bolso contra ela mesma, 1v1 com os heróis de passiva opcional, 60 sementes; o programa ficou fora do git) mostrou que 24 de 60 partidas chegam ao nível 8 e pedem a confirmação. Duas delas, as de partida mais curta, foram gravadas pelo Python até o fim: `h-1v1-silverarrow-arien-completa` (281 decisões, 1 pedido) e `h-1v1-swift-silverarrow-completa` (367 decisões, 7 pedidos). O Python jogou as duas **com o mesmo número de lances que a varredura do Rust previra** (281 e 367) e as 8 decisões saem iguais. Outras duas varreduras (500 sementes de 1v1 e de 2v2 em 3 rodadas, os 32 heróis) acharam o que as 12 partidas não exercitavam em `choose_input`: a limpeza de fichas (`h-1v1-mortimer-swift`, 3 pedidos) e a ficha que fecha o texto da carta (`h-1v1-rowenna-nebkher`, 2); gravadas também, em 3 rodadas. O teste falha se um dos 13 tipos de pedido ou um desses caminhos sair do fixture. O que as 16 partidas exercitam em `answer.rs`, contado por `Thumb::coverage` (`answer:...`): ensaios de opção (`SELECT_NUMBER` 69, `SELECT_CARD` 4, `SELECT_UNIT` 3) e de peça (2), exploração ao acaso (26), escolha de cor (30), só aliados na mesa (95), carta de volta do descarte (10), movimento que o inimigo oferece (14), defesa ensaiada (23), habilidade de abertura ao vivo (7), nenhum alvo ao alcance (11). **Sem partida gravada:** o upgrade sorteado sem ensaio (`try_upgrades` desligado, ou uma carta só), que o gerador de produção não usa.
- **Fixture.** `regra-de-bolso.jsonl.gz` passou de 12 para 16 partidas (de 3.045 para 3.957 decisões; as 12 primeiras saem **iguais** ao versionado, conferido linha a linha depois de descomprimir, e os 12 `meta.json` também) e a pasta `tests/fixtures/bot/` ficou com 11,2 MB (teto de 15). O M1 refaz agora as 26 partidas do B0 (4.645 decisões) e o M2 as 19 (16 da regra de bolso e 3 do bot aleatório: 10.202 decisões, 44.983 passos um a um e 4.966 paradas no combate), tudo igual.

**Régua da regra de bolso inteira** (as 16 partidas, um núcleo para cada lado, `nice 19`, a máquina carregada por outras sessões: **ordem de grandeza**; o PC x86_64, o Pi e o Mac ficam para o B10). Rust: `bot/examples/regua.rs --regra` (cpu 5; confere os lances fora do tempo; cria a partida, joga com `Thumb::new(.., Config::production())` e guarda a lista de lances, 3 medidas de 15 s). Python: `tools/conferencia/bot/regua.py --grupo regra` (cpu 6, uma passada, caminho de produção sem nenhum gancho; os lances saíram iguais aos gravados nas 16):

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| partidas por segundo (as 16) | 0,0329 (487 s as 16) | 23,3 (23,1; 23,3; 23,5) | **709×** |
| lances por segundo | 8,1 | 5.763 | 709× |
| 1v1 (8 partidas, 4 até o fim), por partida | 17,4 s | 13,0 ms | ~1.340× |
| 2v2 (5), por partida | 31,3 s | 62,7 ms | ~500× |
| 3v3 (3), por partida | 63,7 s | 105,2 ms | ~600× |
| pico de memória | 902 MB (o processo todo, com o `torch` importado, `/usr/bin/time -v`) | **13,3 MB** (`VmHWM`; 11,8 MB antes da primeira partida: heróis, mapas e a tabela das partidas) | |

A razão por mesa vale pela coluna, não pela média entre mesas (cada uma mistura partidas cortadas e inteiras). **Memória:** o pico é o mesmo com 80 partidas (3 s) e com 1.024 (45 s), 13,3 MB: nada cresce com o número de partidas (o que o `Thumb` guarda vive e morre com a partida: três vetores de uma entrada por carta, a `ZoneTable` do mapa, um gerador por herói; os rastros e a cobertura só existem ligados). **O que a régua diz:** a regra de bolso deixa de ser o gargalo do Python (de 32% do tempo da geração, seção 1.2); jogando a regra de bolso sozinha, uma partida inteira de 1v1 custa 13 ms. O motor (`src/`) e o servidor não mudaram neste passo, então a régua do motor não foi repetida.

**O sorteio do oculto no Rust (B7, 09/12).** `bot/src/determinize.rs` (`goa2_bot::determinize(&game, &st, perspectiva, &mut rng) -> Result<State, Error>`) refaz `automata/runtime/determinize.py` com as hipóteses de `knowledge::hypotheses` (as mesmas de `card_knowledge`, agora ordenadas como o `sorted` do Python e com a escada de itens `Items`: exatos, com sobra de efeito, ignorados). Fora do planejamento é só a cópia, sem gastar palavra. No planejamento, para cada outro herói na ordem da mesa: volta as cartas confirmadas à mão (`uncommit_card`), sorteia o baralho entre as hipóteses (`choice` = `randbelow`; os heróis fora do padrão, Min, Dodger e Snorri, só pelo nível), refaz as cartas comuns (`_apply_loadout_hypothesis`) e sorteia de novo cada carta confirmada da mão nova (`commit_card`); a vaga da perspectiva sai da lista enquanto os outros recomprometem e volta no **fim** (a ordem do dicionário do Python muda). **O estado verdadeiro nunca muda** (`st` é `&State`) e a cópia é a única alocação.

**Provas do B7** (`cargo test --release -p goa2-bot --test hidden --test gate`; gravador `tools/conferencia/bot/gravar_oculto.py`, nada editado na referência):
- **Igual ao Python, chamada a chamada** (`the_draws_equal_the_python_ones_in_the_games` e `..._in_the_search`): o gravador joga de novo as partidas do B0 pelo caminho de produção e, em cada chamada do `determinize`, grava o herói, a semente do gerador, a posição dele antes e depois (palavras de 32 bits) e o que o sorteio deixou em cada outro herói. O Rust refaz a partida pelos lances, repete a chamada no estado da decisão com o gerador na mesma posição e tem de sortear o mesmo e parar na mesma palavra. **6.707 chamadas, nenhuma diferença:** 4.879 em 25 partidas (as 16 da regra de bolso, 1v1, 2v2 e 3v3 com os 32 heróis, em todas as decisões de planejamento; as 9 do bot aleatório até o fim, com níveis altos) e 1.828 nas 5 partidas da busca com a nota de material (1v1 com Razzle, 2v2 com Min, Emmitt, Dodger e Mortimer, 3v3 com seis dos oito pedidos), das quais 672 no planejamento (a posição do gerador conferida também nas outras, onde só clona). Nas 4.879 o gravador **força** os dois caminhos de reserva das hipóteses (o Python só cai neles se os itens públicos não batem; 1.402 chamadas com `force`: itens com sobra e só as cartas reveladas) e faz 27 chamadas de um herói de duas cartas que já confirmou a primeira e avisou "terminei" enquanto outro planeja (`planning_done`). Cobertura: 972 chamadas com a perspectiva já confirmada, 103 com a segunda carta (Emmitt) escondida, 154 com um herói que passou; por herói sorteado, o caminho E (itens exatos) 14.004 vezes, A (itens com sobra) 3.846, F (só as reveladas) 1.923 e N (Min, Dodger, Snorri: só o nível) 2.089.
- **O que o sorteio não pode mexer.** Em cada chamada o teste confere que o estado verdadeiro ficou igual (`Debug`), que o herói da perspectiva não mudou e que, devolvidos ao que eram os campos que o sorteio refaz (mão, descarte, vagas jogadas, carta da vez e segunda, as cartas do baralho, as confirmações), o resto do estado é o verdadeiro. E a regra de visibilidade: onde o sorteio deixou a mesa como estava, a **visão que o frontend monta para a perspectiva** (`view::build`) é a mesma que no estado verdadeiro (4.046 das 4.879 chamadas das partidas; nas outras 833 o Python muda a mesa, ver abaixo).
- **Portão de dependências** (`bot/tests/gate.rs`): o `Cargo.lock` mostra que `goa2` e `goa2-bot` não alcançam `tokio`, `axum` nem `hyper`; o servidor depende do bot, nunca o contrário (o `cargo tree -p goa2-bot` dá o mesmo).

**Régua do sorteio** (as 821 decisões de planejamento das 16 partidas da regra de bolso, o `determinize` do herói que decide, só ele cronometrado; Rust no cpu 5, Python no cpu 6, `nice 19`, a geração de produção nas cpus 0-3 e 8-11: **ordem de grandeza**):

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| sorteios por segundo | 518,1 (passadas: 518,1; 471,0) | **64.770** (7 passadas: 64.013 a 66.700) | **125×** (137× contra a pior passada do Python) |
| microssegundos por sorteio | 1.930 | 15,4 | |
| 1v1 / 2v2 / 3v3 (µs por sorteio) | 2.080 / 1.712 / 1.978 | 16,4 / 16,3 / 11,0 | |
| memória | | `VmRSS` 74.220 kB antes e depois das 7 passadas (5.747 sorteios), `VmHWM` igual: **nada cresce** (os 74 MB são os 821 estados guardados pela régua) | |

O sorteio roda **uma vez por simulação** (9 por decisão de busca): a 15 µs são 0,14 ms por decisão contra 17 ms no Python, sem peso na busca. O tempo é a cópia do estado e a lista de hipóteses; nada foi otimizado, porque a medida não pede.

**O motor** só ganhou uma comparação em `card_visible_to` (a segunda carta), fora do caminho que a régua mede: alternando o binário sem e com ela no cpu 5, a régua de sempre deu 877.304 contra 878.413 decisões/s e o `--mesa` 522.250 contra 523.017 (`docs/construcao.md`, "O B7 na régua").

**O bot `random` do servidor** (F13) deixou de ter o sorteio próprio: `goa2_bot::random::{pick_card, pick_option, pick_upgrade}` são as três escolhas do `RandomAgent` (na mesma ordem de sorteios) e servem ao `RandomBot` do condutor e ao `bots::random` do servidor, que só traduz a `Task` para elas. Nenhum lance mudou: `server/tests/` verde e as sondas de bots do F13 contra o Python, mesma semente nos dois servidores, **0 diferenças fora da lista** em `1x1` (326 quadros, logs iguais com 101 linhas, `cruzar_log.py` IGUAL) e `2x2 --varia --rollback-a-cada 7` (542 quadros, logs iguais com 198 linhas, 12 `ROLLBACK`, 88 pedidos com `can_rollback`), mais a tabela de criação (141 linhas, 132 casos) igual. Uma primeira rodada do `2x2` deu só a diferença conhecida do contador `a<n>` da sonda (ela conta voltas do laço de espera) e uma mensagem de espera a mais; a segunda, 0.

**Achado sobre o sorteio do Python (reproduzido, não corrigido).** Em 833 das 4.879 chamadas das partidas o baralho sorteado **tira da mesa uma carta que o herói jogou à vista** e põe na mão dele as cartas de outra melhoria de cor (ex.: o Brogan de nível 2 melhorou o verde, com `war_drummer` na mão, e jogou `brutal_jab`, de nível I azul; o mundo sorteado melhora o azul, com `mighty_punch` na mão, tem `None` na vaga de `brutal_jab` e devolve o verde ao nível I, `brogan_shield`). Causa: `_matches_reveals` só usa as cartas reveladas de nível II e III como prova; a de nível I jogada em público (que prova que a cor **não** foi melhorada) não limita a hipótese, e `_apply_loadout_hypothesis` joga fora da mesa toda carta comum que a hipótese não tem ativa. O Rust faz o mesmo para dar o mesmo sorteio; consertar é mudar o Python (e o treino) e fica para o Jonathan decidir. Efeito na busca: o oponente sorteado às vezes tem uma jogada passada que não fez e uma mão de nível II que ainda não escolheu.


**A rede.** `runs/gen1/h3-b-model` da referência (`/var/www/html/goa2/goa2-backend.wt/ludoroo-ai/runs/gen1/h3-b-model`, 3.570.160 bytes, `weights.pt` com 3.479.141; digest `e4ddfcb5d856d1d6e83911408033921d6f7c01dc71a6a5971aacfc0b87a86d37`). **Os pesos não vão para o git.** O escopo do modelo lista **34 heróis**, os 32 jogáveis mais `Knight` e `Rogue` (heróis de teste que `register_all_effects()` registra e o gerador conta no escopo): o vocabulário e o `hero_adapter_versions` da tradução têm de aceitar os dois.

**A tradução no Rust (B4, 09/12).** `bot/src/tensor/` (seção 3.3), `bot/tests/tensor.rs` e `bot/tests/traducao.rs`, o gravador `tools/conferencia/bot/gravar_traducao.py` (no `regravar_bot.sh`) e `tests/fixtures/bot/traducao.json.gz` (53 KB: o que o Python de produção calcula sem partida, ver abaixo). O condutor ganhou um gancho opcional no `Observer` (`WATCH`, `step` e `settled`, desligado por padrão e sem custo quando desligado: a régua do bot aleatório e as provas do B2 e do B3 seguem iguais) para o acompanhamento das fronteiras ver o estado a cada passo da pilha.

**Provas do B4** (`cargo test --release -p goa2-bot --test tensor --test traducao`):
- **Sem motor** (`tensor.rs`, 8 testes), tudo contra o que o Python de produção calculou: o BLAKE2b à mão contra o `hashlib` (16 vetores, saídas de tamanhos diferentes); o hash de texto, bit a bit, para os **369 textos** (todo texto de opção do material do B0, mais escapes de JSON, fora do ASCII e os limites de 120 e 121 caracteres); o JSON canônico (12 casos); **175 índices de vocabulário** (palavra conhecida, desconhecida e ausente, em toda coluna categórica); a **numeração das cartas viradas** (2 cenários, 34 cartas, passados ao `_GraphBuilder._cards` de verdade: cartas iguais, listas com buraco, só a contagem, carta única fora de lista); a **ordem de texto das casas, zonas e faixas dos 6 mapas embutidos** (`-10` antes de `-1`, antes de `0`); e os dois esquemas (digests e os 34 heróis).
- **Conferência bit a bit** (`traducao.rs`): o teste refaz as partidas gravadas pelo condutor (`Tape` mais `play`), traduz **cada raiz de decisão** e **cada fronteira estável** (nos dois instantes, uma linha por herói que decidiu, na ordem do Python) e compara com a linha do `.npz` **tensor a tensor**: 104 tensores por linha de jogada e 93 por linha de valor, formato, tipo e cada um dos elementos (os `float32` pelos bits). A mensagem de falha diz a partida, a decisão, o tensor, o índice, a coluna do esquema e a origem provável da diferença (a visão do jogador, a topologia do mapa, os números do pedido ou a tradução do contexto). Resultado: **9 partidas (7 da regra de bolso e 2 da busca com a rede), 1.440 linhas de jogada e 932 de valor, 467.452 tensores, nenhuma diferença**; as contagens de linhas também batem com o `meta.json` (`policy_rows`, `value_rows`).
- **Nas 17 partidas que só têm `meta.json`** (9 da regra de bolso, as 4 que a parte 2 do B3 trouxe entre elas, e 8 da busca) o teste traduz a partida inteira, e a tradução não dá erro nem `panic` em nenhum dos pedidos (as 16 da regra de bolso trazem os 13 tipos, o B3 prova a cobertura; só as 4 novas trazem o `CONFIRM_PASSIVE` e a limpeza de fichas) e produz **o número de linhas de jogada e de valor do `meta.json`**: regra de bolso 2.895 de jogada e 1.862 de valor nas 16 (3.957 decisões); busca 688 e 333 nas 10.
- **A mutação de sanidade** (`a_single_changed_element_is_found_in_every_array`): um bit trocado em cada um dos 104 tensores de uma linha de jogada e dos 93 de uma linha de valor, um por vez, **sempre** é achado, e a mensagem começa pelo nome do tensor. Sem isso, "nenhuma diferença" poderia ser só o teste sem olhar para um tensor.
- **Que decisões têm linha.** Regra de bolso: toda decisão com 2 ou mais candidatos, que não seja planejamento só de passe, tenha pedido com opções e não seja `NONE`; o `UPGRADE_PHASE` só quando o lance gravado tem a lista de notas (5 elementos), visto pelo herói que sobe; o valor tem uma linha por herói que decidiu desde a fronteira anterior (em ordem de id), nas duas fronteiras. Busca: toda raiz da busca, de qualquer tamanho.

**Régua da tradução** (um núcleo, cpu 5, `nice 19`, a máquina com a geração de produção nas cpus 0-3 e 8-11 e outras sessões; as 7 partidas da regra de bolso que levam `.npz`: o Python traduz as 1.305 linhas de jogada e as 862 de valor que grava, e o Rust as 1.773 decisões (as 1.305 com linha e as sem) e as mesmas 862 fronteiras). **O que se mede nos dois lados é a posição até as tabelas que a rede lê**: no Python `encode_decision`/`encode_stable_value` (a visão e o grafo) mais `collate_*` (os tensores), pelo caminho de produção; no Rust `Translator::policy`/`value` (a visão em JSON do `view.rs`, o grafo e os candidatos), sem o `row.rs` (que só empacota para o `.npz`). Python: `regua.py --grupo traducao` (3 passadas, cpu 7); Rust: `cargo test --release -p goa2-bot --test traducao translation_ruler -- --ignored --nocapture` (4 passadas).

| | Python | Rust | Rust ÷ Python |
|---|---|---|---|
| jogada, traduções por segundo | 24,05; 24,61; 23,48 (41,6 ms cada, a primeira) | 4.346; 4.259; 3.520; 3.957 (mediana 4.108, 243 µs; melhor 230 µs) | **171×** na mediana, 177× na melhor contra a melhor |
| valor, traduções por segundo | 24,80; 25,74; 24,53 (40,3 ms) | 4.393; 4.316; 3.576; 4.014 (mediana 4.165, 240 µs) | **168×** na mediana |
| só a visão em JSON (uma por jogada) | | 7.200 a 8.700 por segundo, 115 a 139 µs | metade do tempo da tradução |
| alocações por tradução | | **2.003** (1.949 da visão em JSON e **54 da tradução**) | |

No Python a tradução de uma posição leva uns 40 ms, metade no grafo (`encode_*`: 20 ms) e metade nos tensores (`collate_*`: 21 ms). A primeira versão da tradução fazia 3.000 traduções por segundo (340 µs, 2.525 alocações); passou a 4.300 (230 µs, 2.003) quando a numeração das cartas deixou de montar um texto por carta (agora o JSON canônico só das cartas sem rosto, num texto de trabalho reaproveitado a cada chamada, e a posição dentro do grupo no lugar de um dicionário de contagem): **a tradução propriamente dita faz hoje 54 alocações por chamada** (listas de trabalho e as tabelas de busca por id que o grafo monta a cada posição) e o resto é a visão em JSON do `view.rs`, que o B4 reaproveitou por pedido do roteiro (a regra de visibilidade fica numa só), a 117 µs e 1.949 alocações por visão. **Isso fica como a próxima otimização do B9** e não como defeito do B4: quando a folha hybrid chamar a tradução 9 vezes por decisão, são ~2 ms por decisão contra 1,2 a 1,4 ms da rede (seção 4.5): a tradução passa a ser tão cara quanto a rede, então vale ler o grafo direto do `State`, sem passar pela visão em JSON (a conferência bit a bit já existe para provar que continua igual). **Memória:** nada cresce sem teto (o cache de hash tem teto de 4.096 textos por coluna, o de mapas guarda no máximo 8 mapas, e as tabelas de trabalho são reaproveitadas a cada chamada); o processo inteiro do teste da régua (4 passadas, as partidas gravadas decodificadas e os dados dos heróis incluídos) chega a **70,5 MB** (`VmHWM`), um teto do tradutor e não o gasto dele (não medi o tradutor sozinho).

**O que o B4 mexeu no motor.** Quatro pontos pequenos: `engine/topology.rs` (`are_connected_neutral`, a vizinhança sem ocupantes), `domain/view.rs` (10 funções `pub`: `head_fields`, `mid_fields`, `team_head`, `hero_view`, `team_minions`, `effects`, `markers`, `tokens`, `board_entities`, `hero_pieces`, `entity_locations`), `domain/wire.rs` (`option_id` `pub`) e `engine/steps/spells.rs` (a marca `revealed_to_chooser`, só no jogo ao vivo). Régua do motor alternando o binário da `origin/main` e o da árvore (cpu 5, 8 s por passada, 3 rodadas de cada, mediana das rodadas da passada mediana de cada uma, em decisões por segundo): régua de sempre **471.100 contra 473.691** (a máquina carregada: as rodadas deram 471.100, 369.619 e 863.565 antes e 471.202, 473.691 e 872.044 depois, par a par iguais no ruído); `--mesa` **511.943 contra 519.970**, e as 24 linhas de resumo (`digest`) e as 20 partidas conferidas saem **idênticas** nas duas.

## 4. A rede nos três alvos

### 4.1 O que a rede é

h3-b: 846.378 números (3,5 MB), todos em 32 bits. Uma rede de grafo: cada peça e cada ligação vira um vetor de 64, duas rodadas de troca de mensagens pelas ligações, um resumo de 128 e duas cabeças (jogadas e quem ganha). Só o caminho de "quem ganha", o único que a busca hybrid usa, são 767.209. Operações: multiplicação de matriz, ReLU, tabela de consulta, soma por destino, média, tanh. Nenhuma camada de atenção ou de normalização.

Uma posição 2v2 tem ~640 peças (572 são casas do mapa) e ~3.700 ligações (3.473 fixas do mapa). Medido nas linhas do B0 (B5): 624 peças e 3.752 ligações em 1v1, 632 e 3.826 em 2v2, 763 e 4.805 numa 2v2 no mapa maior (696 casas). A média de 2.268 candidatos em 320 linhas de jogada dá 7 por decisão.

### 4.2 As opções

| Opção | Em termos leigos | A favor | Contra |
|---|---|---|---|
| **A. Conta à mão no Rust** | escrever no Rust as mesmas contas que o PyTorch faz, lendo os pesos de um arquivo simples | não mexe no modelo Python; nenhuma biblioteca externa; o mesmo código nas três máquinas; memória mínima; permite atalhos que só valem para a nossa rede | toda mudança de arquitetura no Python tem de ser repetida no Rust (a conferência da seção 3.4 pega o esquecimento); sem placa de vídeo |
| **B. `tract`** | um motor de redes pronto, todo em Rust, que lê a rede num formato padrão (ONNX) | não escrevemos as contas; roda nas três máquinas | exige a correção no modelo Python (abaixo) e instalar pacotes de exportação; desempenho na nossa rede **não confirmado** |
| **C. `ort` (ONNX Runtime)** | o motor de redes da Microsoft | o mais usado; usa placa de vídeo | a mesma correção e os mesmos pacotes; os binários pedem uma biblioteca que o PC não tem (libc++, conferido de novo); binário para o Pi **não confirmado** |

O que os tickets 03 e 05 já disseram, e o que conferi agora:
- **A rede não exporta como está.** Confirmado rodando: `torch.export` falha em `models/shared_encoder/model.py:159` (o laço sobre `torch.unique(...).tolist()`). A correção é percorrer a lista fixa dos 12 pares de ligação com soma densa: mesma matemática, último bit diferente. O exportador ONNX em si não foi testado: `onnx`, `onnxscript` e `onnxruntime` não estão instalados no ambiente da referência.
- **Latência:** o ticket 03 não achou número publicado para rede deste tamanho. Agora há a linha de base: 24 a 31 ms por avaliação no PyTorch, lote de 1.
- A "terceira via" do ticket 03 (conta à mão) é a opção A.

### 4.3 Por alvo

| Alvo | Para quê | Recomendação |
|---|---|---|
| PC (Ryzen 5700X3D, RTX 5060 Ti) | geração em escala, treino, servidor | opção A na CPU, uma avaliação por thread. A placa fica para o treino; usá-la na geração é a decisão 7 |
| Mac M3 Pro | geração, servidor | opção A, o mesmo código |
| Pi 4, 1 GB | servidor e bot ao vivo (decisão 6) | opção A, o mesmo código; geração não faz sentido lá |

Por que a placa de vídeo não entra agora: lote de 1 não se paga numa placa, e juntar lotes exige um avaliador central recebendo posições de muitas partidas ao mesmo tempo. É o desenho do ticket 03 e continua possível: a busca chama a rede num ponto só. Vale a pena se, com o resto no Rust, a rede passar a dominar o tempo e a opção A já estiver no limite. Isso se mede, não se decide agora.

O atalho que a opção A permite, **feito e medido no B5**: a primeira conta de cada ligação é linear em três partes (origem, destino, ligação), então a parte da origem e a do destino se calculam uma vez por peça e só se somam por ligação; a segunda conta roda uma vez por destino sobre a soma. É a mesma matemática com arredondamento diferente no último bit (seção 3.4). Resultado e números na seção 4.5.

### 4.4 Orçamento de memória no Pi

O Pi tem 1 GB para o sistema inteiro. Proposta: o processo do servidor com os bots fica em **até 200 MB**, medido por um teste que joga uma partida 3v3 de bots e lê o pico de memória.

| Item | Tamanho | Base |
|---|---|---|
| Pesos da rede | 3,5 MB | medido: o arquivo exportado tem 3,41 MB; na memória 3,52 MB (as tabelas de embedding dobradas na primeira camada) |
| Rascunho da rede por thread | 3,1 MB | medido (B5): reservado depois de avaliar as 536 linhas, as maiores com ~760 peças e ~4.800 ligações; a entrada tem teto (16.384 peças e 65.536 ligações no total, 4.096 candidatos), que deixa o pior caso em uns 90 MB (conta de cabeça: 1,5 KB por peça e 0,5 KB por ligação com colunas, mais o vetor temporário) |
| Estados copiados por thread | abaixo de 1 MB | **estimativa**; o tamanho do `State` em 3v3 não foi medido |
| Árvore de busca por thread | teto fixo de nós | a árvore é descartada a cada decisão; o teto é o número de simulações vezes a profundidade |
| 4 threads de busca | ~20 MB | soma dos três acima |
| Dados fixos (heróis, mapas, efeitos, binário) | dezenas de MB | **não confirmado** |

Regras que saem daqui: a árvore tem número máximo de nós, alocado uma vez; a busca por prazo tem também um teto de simulações; nenhum cache cresce sem limite (os do Python que não têm teto estão listados na seção 6). Para comparar: um processo de busca do Python ocupa 400 a 580 MB.

### 4.5 A rede à mão: o que ficou pronto e a régua (B5, 09/12)

**O que há.** `bot/src/net/` (crate `goa2-bot`, sem biblioteca nova, sem `panic` em dado do arquivo ou da posição): `Net::load` lê o arquivo de pesos, confere assinatura, arquitetura, forma de cada tensor, tamanho e CRC e recusa peso não finito; `Net::value` (a cabeça de valor, `tanh`, o caminho da busca hybrid) e `Net::policy` (um logit por candidato) são os dois pontos de entrada, sobre um `Scratch` que o chamador reaproveita (depois da primeira posição de um tamanho, avaliar não aloca). O arquivo `goa2-net-v1` (3,41 MB, um modelo só, h3-b, digest `e4ddfcb5d856...`) é escrito por `tools/conferencia/bot/exportar_rede.py`, que **recusa** o que o Rust não implementa (arquitetura, estrutura de módulos e código do `forward` conferidos por selo; receita e armadilhas em `docs/construcao.md`). `tests/fixtures/rede/` guarda o arquivo e a cópia do `manifest.json`; `bot/tests/net.rs` confere que um bate com o outro.

**A conta.** Mesma matemática do PyTorch, com a soma reorganizada: embeddings dobrados na primeira camada de cada codificador; a primeira camada da mensagem separada em origem, destino e ligação (uma multiplicação por peça em vez de uma por ligação; a ligação sem colunas é um vetor só por tipo); a segunda camada uma vez por destino sobre a soma das saídas da primeira (mais contagem vezes o viés); só as peças que são extremo de alguma ligação do tipo entram nas projeções. O núcleo de multiplicação trabalha com duas linhas por vez e blocos de 16 colunas com os acumuladores em registradores. Existem dois caminhos com a **mesma ordem de soma** (então os mesmos bits): o portátil (SSE2 no x86_64, NEON no Mac M3 e no Pi 4) e, no x86_64 com AVX2, o mesmo código compilado com AVX2, escolhido a cada chamada (`is_x86_feature_detected!`). Esse é o único `unsafe` do crate (duas chamadas), justificado pela medida abaixo (1,65× no PC).

**Conferência** (seção 3.4): 536 linhas, maior diferença escalada 8,9e-6 na jogada e 7,7e-7 no valor, nos dois caminhos.

**Régua.** Mesmas 536 linhas do B0 (as posições reais de 1v1, 2v2 e 3v3), um lote de 1 no tamanho real, uma thread, só a conta da rede (a montagem do lote fica de fora nos dois lados). PC de trabalho (Ryzen 5700X3D, cpu 5, a geração rodando nas cpus 0-3 e 8-11 e outras sessões nas vizinhas; vale a menor média de passada em 5 rodadas alternadas), ms por avaliação:

| Mesa | Cabeça | Linhas | PyTorch | Rust portátil (SSE2) | Rust com AVX2 | PyTorch ÷ AVX2 |
|---|---|---|---|---|---|---|
| 1v1 | valor | 60 | 18,0 | 2,04 | 1,24 | 14,5× |
| 1v1 | jogada | 77 | 19,4 | 2,09 | 1,25 | 15,6× |
| 2v2 | valor | 84 | 18,8 | 2,28 | 1,41 | 13,3× |
| 2v2 | jogada | 129 | 20,2 | 2,35 | 1,42 | 14,3× |
| 3v3 | valor | 72 | 18,7 | 2,26 | 1,39 | 13,5× |
| 3v3 | jogada | 114 | 20,1 | 2,30 | 1,40 | 14,5× |

O PyTorch aqui (18 a 20 ms) é menor que os 26 a 31 ms da seção 1.2 porque é só `forward_policy` e `forward_stable_value` com `torch.inference_mode`, sobre linhas já recortadas, e porque a medida de 1.2 foi feita com a máquina mais carregada; contra os 26 a 31 ms, o ganho é de 20 a 25 vezes. A cabeça de jogada custa quase o mesmo que a de valor porque o grafo (~4.000 ligações) domina; a diferença entre as duas cabeças é de ~0,01 ms. Passo a passo da primeira versão (3,5 a 3,9 ms) até aqui na `docs/construcao.md` ("A rede à mão"). Se a busca hybrid fizer ~100 simulações por decisão, a rede passa a custar ~140 ms por decisão por thread (a ser conferido no B9), contra 1,9 a 2 s no PyTorch.

**Memória.** Pesos 3,52 MB; rascunho 3,09 MB reservados depois de avaliar todas as linhas (os maiores casos, ~760 peças e ~4.800 ligações); teto da entrada em 16.384 peças e 65.536 ligações no total (pior caso do rascunho em uns 90 MB). O programa da régua inteiro, com as 536 posições e os `.npz` lidos em memória, fica em 77 MB de pico (`VmHWM`).

**Como medir nas três máquinas** (o binário procura os pesos em `tests/fixtures/rede/` a partir da pasta do pacote `bot`):
- PC: `taskset -c 5 nice -n 19 cargo run --release -p goa2-bot --example regua_rede -- 3` (e `-- 3 --portatil` para o caminho do Mac e do Pi); o PyTorch: `tools/conferencia/bot/regua_rede.py 3` com o ambiente da referência (`CUDA_VISIBLE_DEVICES=""`, `PYTHONHASHSEED=0`).
- Mac M3 Pro: `cargo run --release -p goa2-bot --example regua_rede -- 3` (o macOS não fixa núcleo: feche o que puder e repita 3 vezes, vale a coluna `min ms`). A conta é a portátil, com NEON (4 floats por registrador, como o SSE2); o que se espera pelo número do PC é algo entre a coluna portátil e a do AVX2, **a medir**.
- Pi 4: `cargo build --release -p goa2-bot --example regua_rede` (lá ou no PC, com `--target aarch64-unknown-linux-gnu`), copiar `target/release/examples/regua_rede` e a pasta `tests/fixtures` para a mesma estrutura (`bot/` ao lado de `tests/`, ou rodar `cargo run` dentro do repositório), e `taskset -c 3 ./regua_rede 3`. No fim o programa imprime o rascunho e o pico de memória; o orçamento da seção 4.4 é de 200 MB para o processo inteiro. O número esperado no Pi 4 (Cortex-A72, 4 floats por registrador, sem AVX2) é **não medido**; a conta portátil do PC é o limite de baixo da estimativa: o A72 faz menos operações por ciclo e roda a ~1,8 GHz, então conte com uma ordem de 10 ms por avaliação.

## 5. O formato de troca com o treino

**Não muda.** O que a geração escreve hoje, por partida, numa pasta:

- `policy-NNNNN.npz` e `value-NNNNN.npz`: pedaços de até 64 linhas, em ordem cronológica. 202 arrays no de jogada e 191 no de valor, com nomes `t/<PEÇA>/<campo>`, `r/<LIGAÇÃO>/<campo>`, `d/`, `c/`, `v/`, mais `policy_targets` ou `red`. Tipos: float32, int64 e bool. Dentro do pedaço as linhas são completadas até o maior tamanho (−1 nos índices, 0 no resto). Arrays de largura zero existem e são exigidos.
- `meta.json`: times, semente, vencedor, rodadas, contagens de linhas e pedaços, `format` (`goa2-gen1-npz-v1`), os dois digests de esquema, a identidade da partida e a lista de lances (`moves`).
- A pasta só aparece com a partida terminada e com vencedor (grava numa pasta escondida e renomeia).

O que o treino lê (`scripts/train_gen1_npz.py`): só os tensores e, do `meta.json`, `format`, os dois digests, `winner` e as contagens. Não lê a lista de lances nem confere a identidade da partida. O alvo de valor sai de `red` mais o vencedor; os alvos das tarefas extras saem dos próprios arrays e dependem da ordem das linhas.

Para o Rust:
- Grava os mesmos nomes, tipos e formas. Copia os digests dos `*_schema.json` do modelo.
- Mantém pedaços de 64 linhas: cada pedaço pesa igual num passo de treino, então mudar o tamanho mudaria o peso das linhas.
- Mantém a lista de lances. Ela é o que permite refazer a tradução e é o material da conferência.
- A identidade da partida (`game`, `game_id`) fica como texto próprio do gerador Rust, com o commit deste repositório. Ninguém confere esses campos no treino; o que a página de status exige é **não confirmado**.

No sentido contrário (do treino para o Rust) entra um arquivo novo por modelo: os pesos em formato cru, na ordem em que o `manifest.json` já lista nome, tipo e forma de cada tensor. Uma ferramenta Python pequena neste repositório lê o `weights.pt` e escreve esse arquivo; a branch `ludoroo-ai` não muda.

**Feito no B6 (09/12).** `bot/src/npz.rs` lê e escreve `.npz` e `.npy` (`float32`, `int64`, `bool`; zip com deflate nível 6, datas 1980-01-01, `.npy` v1.0 com o cabeçalho completado até 64 bytes) e `bot/src/record.rs` é o gravador (`GameRecorder`) e a volta (`split_rows`, `rewrite_game`). Provas (`bot/tests/npz.rs` e `tools/conferencia/bot/conferir_npz.py`), sobre as 9 partidas do B0 com `.npz` (46 pedaços, 2.372 linhas, 9.094 tensores):
- os bytes do `.npy` que o Rust escreve para cada um dos 9.094 tensores são **iguais aos do numpy**; a lista e a ordem das entradas dos 46 `.npz` e o `meta.json` (chaves, ordem, valores, e o texto byte a byte nas 9) são iguais aos gravados pelo Python;
- o Python lê as partidas regravadas pelo Rust com `np.load` (chaves, ordem, tipo, forma e `array_equal`), com `NpzGame` (os 46 pedaços, iguais aos originais) e roda **um passo de `train_gen1_npz`** sobre elas (8 partidas de treino e 1 de validação, CPU), exportando o modelo ao fim;
- teto de memória do gravador: no máximo 63 linhas paradas por cabeça (a 64ª vira pedaço), cada linha com teto de 1 MiB (uma 3v3 pesa ~230 KB), linha com valor não finito é recusada, o pedaço sai tensor por tensor; a pasta escondida é renomeada só no fim e apagada se o gravador cai, e uma pasta de destino que já existe é recusada.

O que o gravador **não** faz ainda: criar as linhas (isso é a tradução, B4) nem escrever `game` e `game_id` próprios do gerador Rust (o chamador passa o texto; `rewrite_game` copia o do Python).

## 6. A interface entre o motor e o bot no Rust

### 6.1 O que o bot precisa do motor

Conferido contra o código de `18ab20b` (09/12). "Hoje" cita arquivo e função; "falta" é só o que o bot ainda pede ao motor, e a fatia (M1 a M4, seção 8) que o entrega. Em branco no "falta": nada.

| Necessidade | Quem usa | No Rust hoje | O que falta |
|---|---|---|---|
| Copiar o estado | busca (1 por decisão, 1 por simulação, até 1 por folha), ensaios | `State: Clone` (`src/domain/state.rs:332`); `heroes` em `CowList`, tabuleiro, posições, ondas e minions em `Arc`. Medido no `--diag` de `performance-1` (`docs/construcao.md`, "Régua de velocidade"): `State` de 552 bytes no lugar, 479 bytes e 4 blocos no heap, **0,31 µs por cópia** (0,21 com a máquina livre); eram 894 ns e ~32 alocações na versão 1 (outra medida, ponto de retomada de Arien × Brogan) | nada (ver 6.2) |
| Listar as opções | todos | `State::request: Option<Request>` (`engine/mod.rs:193`): tipo, jogador, `options: Vec<Sel>`, `can_skip`. **A ordem crua já é conferida:** em toda decisão `input` o gravador de regras guarda o `InputRequest.to_dict()` e `Contract::request` (`tests/trace.rs:615-627`, estrito nos heróis prontos) compara `wire::request_json` com ele por igualdade de `Value`, em que a ordem do array conta; a mão do planejamento entra pelo CRC cru da visão do dono (`:529-546`) e a oferta de upgrade pelo mesmo `request` (`:783`). Planejamento: a mão é `State::heroes[h].hand` | **M1: feito no B2 (09/12).** `bot/tests/m1.rs` refaz as 22 partidas do B0 pelo condutor e compara, a cada decisão, as opções gravadas em ordem crua (`opts`, a mão do planejamento, a oferta de `UPGRADE_PHASE`) com as que o motor oferece (seção 3.7) |
| Números do pedido | tradução (`REQUEST_NUMBERS` = `attack_value`, `defense_needed`, `minion_modifier`; `OPTION_NUMBERS`: carta `defense_value` e `base_defense`, ação `value`), regra de bolso (`defense_value`, `type`, `value`), frontend | `Request::context` e `OptionInfo.metadata`, com os nomes do Python, preenchidos em `engine/combat.rs:510-548` (`attack_value`, `defense_needed`, `minion_modifier`) e `:526-541` (`defense_value`, `base_defense`), mais `valid_hexes` e o resto; conferidos no JSON do pedido. Só saem com a partida "ao vivo" (`Request::live`, `engine/mod.rs:247`, que lê `State::live()`) | **M3: feito (09/12, no B3a).** A chave é `Events::numbers` (`State::numbers()`): `Events::on()` liga tudo (o jogo ao vivo), `Events::numbers_only()` só os números do pedido (o que a regra de bolso usa) e o padrão desliga os dois; desligada, `option_info` e `context` ficam vazios. `bot/tests/numbers.rs` refaz uma partida gravada com a chave desligada, só com os números e ligada: os pedidos só-números têm os números do jogo ao vivo (que `tests/trace.rs` já confere contra o Python), ninguém coleta evento e os lances são os mesmos |
| Aplicar e avançar | todos | `phases::commit_card`, `pass_turn`, `finish_planning`, `uncommit_card` (`engine/phases.rs`); `engine::submit_input`, `engine::process_stack` (`engine/mod.rs:447,473`); para o jogo ao vivo, `Session::advance` (`engine/session.rs:1040`) | **B2: feito (09/12).** `goa2_bot::play` (`bot/src/driver.rs`) é o laço "avance até a próxima decisão e diga quem decide" (`continue_game` e `inspect_next_decision` do Python: quem deve carta, segunda carta do Emmitt, quem responde ao pedido, upgrade) e aplica a resposta; `tests/random_games.rs::decide` fica como está |
| Parar antes de um passo | fronteira estável, `_play_out`, `_rehearse_defense`, folha | `engine::process_stack_until(game, st, stop)` (`engine/mod.rs:502`): `stop(&State, &Frame)` é consultada antes de cada passo, com o passo do topo, e devolve `Halt::Stopped` (parou, o passo continua no topo), `Halt::Asked` (há pedido) ou `Halt::Empty` (a pilha esvaziou). É o `process_stack(stop_before_step=...)` do Python (`goa2/engine/handler.py`; lá a parada vale antes do `should_skip`, aqui também) | **M2: feito no B2 (09/12).** A condição é um parâmetro const genérico de `run_stack` (`STOPPING`, como o `ANCHORED`): `process_stack` e `process_stack_anchored` instanciam `<_, false>` e não pagam nada (régua na seção 8) |
| Eventos como dado | `_play_out` (soma o que aconteceu), servidor | `GameEvent` com tipo, autor, alvo, de/para e `metadata` tipada (`domain/wire.rs:366`; os tipos saem da macro de `EventType`, `:308`); `State::emit` só monta o evento se `State::live()`; ligar é `st.events = Events::on()`, `State::take_events` entrega; desligado a régua não muda (+1%, `docs/construcao.md`, "Ligado e desligado") | **M2:** a mesma chave `live` liga eventos, textos e números do pedido; o bot de busca quer eventos sem textos, ou só a marca `events.seen` (que o ensaio já usa) |
| Ensaio do motor | menu de ação | `probe::choice_does_something`, `_from`, `_asking` (`engine/probe.rs:14-39`) | |
| Ler a receita da carta | regra de bolso (3 pontos constroem, 2 leem a pilha, 6 funções interpretam) | `effects::get_steps`, `get_defense_steps`, `get_on_block_steps`, `get_passive_steps`, `finishing_steps_of` (`effects/mod.rs:535-618`) devolvem `Vec<Frame>`; `Step`, `SelectStep` (`engine/steps/selection.rs:156`, campos `pub`: alvo, chave de saída, filtros, obrigatoriedade), `Filter` e `Bound` (`engine/filters/mod.rs:67,388`) são `pub`, e `Bound::tiles` dá o alcance | **M4 (a): feito (09/12, no B3a).** `probe::resolve_alone(game, st, frame)` resolve um passo numa cópia e devolve o estado e o que ele ofereceu (`Resolved::offered`); `effects::try_get_steps` é o `get_steps` sem o pânico (`None` para um texto não portado). O acessor de alcance do filtro não foi preciso: o `text.rs` lê o `Filter::Range` direto |
| Consultas de regra | regra de bolso | todas `pub`: `rules::can_perform_action` (`:323`), `find_reachable` (`:726`), `safe_zones_for_fast_travel` (`:434`), `fast_travel_has_safe_zone`, `current_primary`, `current_primary_value`, `current_secondary`, `effective_initiative`, `base_stat`, `computed_stat_card`; `effects::compute_card_stats`; `topology::distance` (`engine/topology.rs:105`); `combat::is_immune_to_actor` (`:261`), `active::is_immune_to_attack` (`:691`); `phases::initiative_is_reversed` (`:259`), `planning_open_for_second_card` (`:153`) | **M4 (b): feito (09/12, no B3a).** `Filter::all_pass(filtros, game, st, candidato)` diz se uma unidade passa os filtros de um passo, fora do `SelectStep::resolve`; `rules::can_move_with_card` (o `can_move` com a carta que anda, usado pela esquiva); `replacement_action` virou `pub`; `effects::is_enraged` e `effects::turn_rune_active` são as duas consultas de herói. A distância até a zona de batalha por mapa (`heuristic_agent.py:1442`) só serve à nota de hexágono (`_battle_zone_distances`, parte 2 do B3); é **não confirmado** se existe tabela equivalente |
| Informação oculta | sorteio do oculto, tradução | `phases::uncommit_card` (`:114`) e `Session::uncommit_card` (`session.rs:776`); cartas viradas no estado; para o frontend, `visibility::card_visible_to` (`domain/visibility.rs:82`) e `view::hero_view`/`card_view` (JSON) | **Entrou no B3a (09/12):** `HeroState::revealed`, as cartas reveladas em público (na revelação, no descarte e no palpite; só se escreve com `Game::tracks_reveals`, que `goa2_bot::create` liga e o motor e o servidor deixam desligado), e `bot/src/knowledge.rs` (`public_loadouts`: os baralhos que o público sustenta para um herói, das hipóteses de nível e itens e das cartas reveladas), que o risco de esquiva lê. **Entrou no B7 (09/12):** `goa2_bot::determinize` (`bot/src/determinize.rs`; usa `uncommit_card` e `commit_card` do motor e as hipóteses de `knowledge::hypotheses`, com a escada de itens `Items`) e a regra "o que o herói X vê" **é uma só**: `visibility::card_visible_to` (a que filtra os eventos do servidor; o `determinize` a usa para saber o que é segredo da perspectiva), agora com a segunda carta (`extra`) como no Python. A tradução (B4) lê a visão do herói montada em `view.rs` (JSON); o teste do B7 confere que, onde o sorteio deixa a mesa como estava, essa visão é a mesma antes e depois. O `upgrade_reveal` e os eventos `CARD_REVEALED` e `GUESSED_CARD_REVEALED` (`domain/wire.rs:345`) seguem como estavam |
| Topo da pilha | busca, fronteira estável | `State::stack: Vec<Frame>` `pub`; `Frame { base, step }`, `Step` é enum, `Frame::should_skip(&ctx)` diz se seria pulado; `st.request.is_some()` diz se espera resposta | |
| Sem pânico | geração e jogo ao vivo | `not_ported!` ainda é `panic!` (`engine/mod.rs:38`, 33 ocorrências em `src/`), e `effects::hero_is_ready` só deixa jogar heróis em que nenhum caminho chega a ele; o servidor isola cada comando com `catch_unwind` (`server/src/live/bot_side.rs:381`, `rest_side.rs:236`) | `run_stack` tem `assert!(count <= 1000)` ("laço infinito") e `expect("pediu sem pedido")`: virar erro. O gerador (B10) precisa do seu próprio isolamento por partida |

O ticket 07 perguntava se a receita continuaria legível. Na forma atual do Rust continua: um efeito é uma função que monta a lista de passos com os filtros dentro (`src/effects/arien.rs`).

O que a regra de bolso faz no Python e muda de forma no Rust:
- Ela escreve no estado vivo e desfaz (`current_actor_id`, `heuristic_agent.py:447`, `:1573`) e resolve passos de seleção no estado vivo com um contexto de rascunho (`:1692`). No Rust, com cópia de 1 microssegundo, faz na cópia.
- Ela reconhece situações por texto: três frases de pedido, nomes de classe de passo, chaves de metadados. No Rust viram tipos.
- Listas fixas de cartas por id (`_PIECE_CARDS`, `_ENEMY_CONDITION_SKILLS` com 22 cartas, as cartas de abertura) e duas consultas de herói (`is_enraged`, `active_runes`). São portadas junto com o herói: "herói pronto" passa a incluir a parte dele na regra de bolso.
- Caches sem teto: distâncias até a zona de batalha por mapa (`:1442`) e os três por id de efeito (`:1475`). No Rust, tabelas calculadas uma vez por mapa e por carta, de tamanho fixo.
- A busca detecta laço serializando o estado em JSON (`engine.py:369`). No Rust, um resumo numérico do estado. O que a busca faz ao detectar o laço não li em detalhe: **não confirmado**.

### 6.2 O que isso pede de desempenho

- **Cópia.** Uma simulação faz ~41 cópias; a 894 ns eram ~37 microssegundos (a 310 ns de hoje, ~13), contra 0,30 s da simulação inteira no Python. A cópia de hoje já não é o gargalo. O estado plano e sem alocação (ticket 03) vira otimização com número antes e depois, não pré-requisito.
- **Régua do bot.** As partidas aleatórias por segundo estão na seção 3.7 (B2, `bot/examples/regua.rs` contra `tools/conferencia/bot/regua.py --grupo aleatorio`) e as decisões de planejamento da regra de bolso por segundo também (B3a, `guided.rs planning_ruler` contra `regua.py --grupo planejamento`). As partidas da regra de bolso por segundo também estão na seção 3.7 (B3, `bot/examples/regua.rs --regra` contra `regua.py --grupo regra`). Falta, com o B8: simulações de 2 rodadas por segundo, contra o Python no mesmo núcleo, com os mesmos lances.
- **Threads.** `Game` (o que não muda) é compartilhado por referência; cada thread tem o seu `State`, o seu rascunho da rede e o seu gerador de sorteio. Os pesos da rede são só leitura. Na geração, uma thread joga uma partida por vez; no servidor, as threads de uma decisão somam as visitas no fim, como o `root_parallel` faz hoje com processos.
- **A rede num ponto só.** A folha chama uma função que recebe a posição traduzida e devolve a nota. É o único lugar que mudaria para lotes na placa de vídeo. Não construir o avaliador em lote agora.
- **Memória.** A geração guarda até 64 linhas por tipo antes de gravar o pedaço: ~14 MB por tipo no Python, por partida em andamento. Com 16 threads são centenas de MB, aceitável no PC e no Mac. No Pi não há gravação.

## 7. Decisões para o Jonathan

**Decididas em 07/12/2026: o Jonathan aceitou as 7 recomendações abaixo ("ok para todas").**

**1. A tradução para a rede (ticket 05): a mesma de hoje ou uma nova?**
Recomendo **a mesma, bit a bit**. A h3-b e as sucessoras funcionam direto, as partidas já gravadas continuam valendo e dá para conferir contra o Python. A alternativa é desenhar uma tradução nova: recomeça a linhagem com treino do zero e perde o juiz. Quando o treino pedir uma tabela nova (v6), ela nasce no Python e o Rust copia.

**2. Como a rede roda no Rust.**
Recomendo **escrever a conta à mão** (opção A da seção 4.2): é como refazer no Rust a mesma planilha de contas que o PyTorch faz, lendo os mesmos pesos. Não mexe no modelo Python, não instala nada e serve nas três máquinas. O custo: cada vez que a arquitetura da rede mudar no Python, alguém repete a mudança no Rust, e o teste avisa se esquecerem. A alternativa é um motor de redes pronto (`tract` ou `ort`), que exige a correção no modelo Python e pacotes novos, com desempenho ainda desconhecido na nossa rede. Com a opção A, a pergunta do ticket 05 sobre quem corrige o modelo fica sem dono por enquanto: ninguém precisa.

**3. O sorteio do bot: igual ao do Python ou um novo?**
Recomendo **igual ao do Python**: o mesmo gerador e a mesma ordem de sorteios. É o que permite exigir "mesmos lances" da regra de bolso e da busca, como já se exige do motor. O custo é a regra "não mudar a ordem dos sorteios" enquanto o Python for o juiz. A alternativa (o gerador novo do ticket 03, `rand_pcg`) só permite conferência por estatística, que demora mais a acusar defeito; a rede cega e a busca que ignorava a rede passaram dias assim.

**4. A busca do degrau 2 hoje quase não decide.**
Com 9 simulações e a trava pedindo 8 visitas em cada opção, o lance é sempre a favorita da regra de bolso; a busca só desempata. Em mais da metade das decisões medidas a favorita era única e as simulações não serviram para nada, a ~2,8 s por decisão. Duas saídas, que não se excluem:
- **No Rust:** portar a busca e a trava como estão, com o número de simulações como parâmetro. Recomendo. A paridade vem primeiro, e a pergunta "quantas simulações" fica muito mais barata de responder depois.
- **No Python, já:** ou pular a busca quando a favorita é única (os mesmos lances em distribuição, perto de metade do tempo), ou subir as simulações para 16 ou mais, para a trava poder agir (mais lento na mesma proporção). Recomendo a primeira se o degrau 2 continuar como está, mas isso é do roteiro do bot e de quem cuida da `ludoroo-ai`, com a medição antes e depois de sempre.

**5. O que entra no primeiro porte.**
Recomendo **só o caminho de produção**: regra de bolso, busca hybrid com a trava, bot de referência (nota de material), tradução, rede e gravação. Ficam para quando forem usados a busca guiada pela rede, o professor do degrau 3 e o pipeline antigo. A alternativa é portar tudo que existe em `src/automata`, que triplica o trabalho com código que não roda hoje.

**6. O que roda no Pi.**
Recomendo **o servidor e os bots ao vivo, com teto de 200 MB para o processo**, e nada de geração. Se o Pi for só para hospedar partidas entre pessoas, o teto pode ser menor e a rede nem carrega.

**7. Placa de vídeo na geração.**
Recomendo **adiar com um gatilho medido**: quando a geração estiver no Rust, se a rede passar de metade do tempo e a conta à mão já estiver otimizada, abrir a etapa do avaliador em lote na placa. Ela exigirá então a opção C e a correção do modelo. Antes disso não há como saber se compensa.

## 8. Plano em fatias

Cada fatia tem um teste de conferência que diz quando acabou. **Desde 08/12 os 32 heróis estão no motor** (a Cordelia, beta, fica de fora; `effects::hero_is_ready`), com mapas, faixas, pedidos, eventos e a visão por jogador conferidos partida a partida; então o material de conferência do bot já cobre 1v1, 2v2 e 3v3 com qualquer herói, e o gerador de produção pode trocar para o Rust assim que o bot estiver pronto (B10). O tamanho de cada item é **estimativa** minha pelo que o código tem hoje, em dias de um dev (D); o "hoje" cita arquivo e função da seção 6.1.

### Fatias do motor (bloqueiam o bot)

| Fatia | Entrega | Hoje no motor | O que falta (tamanho) | Pronta quando |
|---|---|---|---|---|
| M1 | opções na mesma ordem do Python | **Feito pelo contrato** (`Request::options` é "na ordem do Python", `engine/mod.rs:198`; `Contract::request`, `tests/trace.rs:615`, compara `request_json` com o `to_dict()` gravado, array a array, em todas as decisões `input` de `tests/fixtures/traces`; a mão do planejamento vai pelo CRC cru da visão) **e pelo condutor** (`bot/tests/m1.rs`) | nada | **Pronta (09/12, no B2):** o teste refaz as 22 partidas do B0 e compara, a cada decisão, as opções gravadas em ordem crua, a mão e a oferta de `UPGRADE_PHASE` (3.733 decisões; seção 3.7) |
| M2 | parada antes de um passo; eventos como dado, desligáveis | **Parada: feita (09/12, no B2).** `engine::process_stack_until` (`engine/mod.rs:502`) com a condição como parâmetro const genérico de `run_stack` (`STOPPING`, ao lado do `ANCHORED`). **Eventos feitos:** `GameEvent` tipado (`domain/wire.rs:366`), `Events::on()`, `State::take_events`, desligado sem custo (`docs/construcao.md`, "Ligado e desligado") | **Fica para o M3:** separar "coletar eventos" de "montar textos" para o `_play_out` do bot querer os eventos sem pagar o texto (0,5 D); vai junto com a chave dos números do pedido | **Pronta (09/12):** `bot/tests/stop.rs` (parar antes de um passo escolhido e seguir dá o mesmo jogo, em cada decisão de 15 partidas) e a régua do motor igual com a condição desligada: alternando o binário da `origin/main` e o novo no cpu 5 (8 s por passada, 3 rodadas de cada, cada passada medida pelo `examples/regua.rs`), a mediana das medianas é **887.346 contra 890.666 decisões/s** na régua de sempre (melhor passada 912.769 contra 924.246) e, na `--mesa`, **524.783 contra 518.597** em 3 rodadas (o "antes" tem 2,3% de variação sozinho entre as rodadas) e **526.075 contra 527.013** em outras 6 (melhor passada 537.122 contra 543.350; uma passada do "depois" foi perturbada, 456.419). Uma primeira alternância, com a máquina mais carregada, deu medianas de 865.215 contra 875.656 e 511.349 contra 476.033 (com passadas perturbadas dos dois lados) e melhores passadas de 905.379 contra 914.676 e 533.380 contra 535.290: sem diferença além do ruído |
| M3 | pedido com os números que o Python manda junto | `Request::context` e `OptionInfo` (`engine/mod.rs:207-210`), com os nomes do Python (`attack_value`, `defense_needed`, `minion_modifier`, `defense_value`, `base_defense`...), preenchidos em `engine/combat.rs:510-548` e conferidos no JSON; **só com `State::live()`** (a mesma chave dos eventos): fora do ar `option_info` e `context` ficam vazios | uma chave própria (nome sugerido: `Events`-irmã, `State::numbers`) para ligar os números sem ligar eventos nem textos, e medir a régua com ela ligada (a busca roda "fora do ar" e o bot precisa dos números); confirmar com o B0 que os números do `REQUEST_NUMBERS`/`OPTION_NUMBERS` batem decisão a decisão, inclusive os pedidos de defesa e de ação com `OptionInfo` de 2 metadados no máximo (1 D) | **Pronta (09/12, no B3a):** a chave `Events::numbers` e `bot/tests/numbers.rs` (seção 6.1). Régua do motor com a chave desligada igual (seção 3.7) |
| M4 | consultas públicas para o bot (seção 6.1) e `uncommit_card` | `phases::uncommit_card` (`engine/phases.rs:114`) e `Session::uncommit_card` (`session.rs:776`); as consultas de regra são `pub` (`rules::can_perform_action`, `find_reachable`, `safe_zones_for_fast_travel`, `current_primary`..., `effects::compute_card_stats`, `topology::distance`, `combat::is_immune_to_actor`, `active::is_immune_to_attack`); `effects::get_steps` e os tipos `Step`, `SelectStep`, `Filter`, `Bound` são `pub` | (a) resolver um passo isolado numa cópia e devolver o que ele ofereceu (`probe.rs` já faz o miolo: 1 D); (b) "esta unidade é alvo válido deste passo", hoje só dentro de `SelectStep::resolve` (1 a 2 D); (c) conhecimento público das cartas (`card_knowledge`: hipóteses de mão, cartas reveladas para sempre) e o sorteio do oculto: **não existe no Rust**, é o B7 (3 a 5 D); (d) a distância até a zona de batalha por mapa: **não confirmado** se já existe | usadas pela fatia B3 sem acesso a campo privado. **Entraram no B3a (09/12):** (a) `probe::resolve_alone`, (b) `Filter::all_pass` e as consultas de regra e de herói (6.1), e do (c) o que o risco de esquiva pede: o registro das cartas reveladas e os baralhos que o público sustenta (`bot/src/knowledge.rs`). **O sorteio do oculto entrou no B7 (09/12).** **Segue aberto:** o (d), que só a parte 2 do B3 pede |

M1 a M3 também servem ao servidor (a ordem do menu, os eventos e os números do pedido vão para o frontend). **O que mudou da versão 1 para a 2:** M1 deixou de ser uma fatia (o contrato já compara a ordem crua); M2 perdeu a metade dos eventos; M3 virou "separar uma chave" em vez de "calcular os números"; M4 ficou com o que o bot de fato pede (passo isolado, alvo válido, oculto) e perdeu `uncommit_card`, que já existe. As partes (a) e (b) do M4 e o M3 entraram no B3a (09/12); **M1, M2, M3, o B2 e o B3 estão prontos** (o B3 em duas entregas, B3a e B3b, 09/12).

### Fatias do bot

| Fatia | Entrega | Depende de | Pronta quando |
|---|---|---|---|
| B0 | gravadores Python: partidas da regra de bolso com notas e sorteios; partidas hybrid com árvore por decisão e notas das folhas; entradas e saídas da rede | nada | **Pronto (09/12):** material 1v1, 2v2 e 3v3 com os 32 heróis em `tests/fixtures/bot/` (10 MB, seção 3.7), reproduzível por `tools/conferencia/bot/regravar_bot.sh`, e a régua do Python |
| B1 | sorteio do Python completo: semente de 256 bits, `random`, `choice`, `sample`, `getrandbits` | nada | **Pronto (09/12).** `PyRandom` em `src/py.rs` semeia por inteiro de qualquer tamanho (256 bits e mais), texto e bytes, e faz `getrandbits(k)` para qualquer k, `randrange`, `randint`, `choice`, `shuffle`, `sample`, `choices` com e sem pesos, `uniform`, `randbytes` e `words_drawn()` (a posição, em palavras de 32 bits); 10.880 chamadas misturadas de 37 sementes batem com a tabela `tests/fixtures/bot/sorteios.json` gravada pelo CPython 3.14 |
| B2 | laço da partida, condutor e bot aleatório | M1, B1 | **Pronto (09/12):** crate `bot/` (pacote `goa2-bot`, só depende do motor), `Agent`, `play`, `RandomBot`; as 9 partidas aleatórias do Python (19.447 lances) saem iguais só pela semente, e **480 vezes mais partidas por segundo** (193 contra 0,40 num núcleo, 9,1 MB de pico; seção 3.7) |
| B3 | regra de bolso, em quatro partes: (a) nota das cartas e leitura da receita, (b) nota das opções por tipo de pedido, (c) ensaios, (d) upgrade | M1 a M4, B0, B1, B2 | modo guiado e depois modo solto (3.2); régua de partidas da regra de bolso por segundo. **Parte (a) pronta (09/12, B3a):** `Thumb::choose_planning`, `score_card`, `card_actions` e tudo o que chamam (a leitura do texto, as regras de mira, Reload! e as escolas de feitiço, as habilidades de condição inimiga, o risco de esquiva, as listas fixas por id), em `bot/src/{thumb,text,dodge,knowledge}.rs`; o modo guiado confere em cada uma das 629 decisões de planejamento da regra de bolso as notas (64 bits), a carta, o gerador e as leituras de texto, mais as do agente do servidor ao vivo (`exact_cards`), as consultas de herói e os priors da busca com a nota de material (seção 3.7); o planejamento faz 13 µs por decisão, ~280 vezes o Python (~240 contra a melhor passada dele). **Partes (b), (c) e (d) prontas (09/12, B3b):** `Thumb::choose_input`, `score_option` e tudo o que chamam, para os 13 tipos de pedido do motor, em `bot/src/answer.rs`; os ensaios (`_option_trials`/`_play_out`, `_rehearsed_defense`, `_piece_choice_score`, `_upgrade_trial`) em `bot/src/rehearse.rs`, numa cópia do estado, com os eventos como dado; `_choose_upgrade`; `Thumb::pick_closes_the_text`. **Modo guiado** em cada decisão de pedido das 16 partidas gravadas (3.136 decisões, 13 tipos de pedido): as 19.100 notas de opção nos 64 bits, as respostas, a posição do gerador antes e depois, os ensaios de defesa e as notas de upgrade; **modo solto**: as 16 partidas só pela semente, 3.957 lances iguais aos do Python, 4 até a vitória; **23,3 partidas por segundo contra 0,033** (709×) num núcleo, 13,3 MB de pico contra 902 MB (seção 3.7). Sem herdar nada a mais: o B8 usa `Thumb` como está (`score_hand` para o prior, `choose_input` dentro das simulações com `Config::production()`) |
| B4 | tradução: (a) números a partir do esquema JSON e hash de texto, (b) visão do jogador e grafo, (c) candidatos da decisão | (a) nada; (b) e (c) M1, M3, B0 | tensores idênticos às linhas gravadas. **Pronto (09/12):** `bot/src/tensor/`, `tests/tensor.rs` e `tests/traducao.rs`; 9 partidas, 2.372 linhas (1.440 de jogada e 932 de valor) e 467.452 tensores iguais bit a bit, mais 17 partidas traduzidas inteiras sem erro e com a contagem de linhas do `meta.json`; **4.346 traduções de jogada por segundo no Rust contra 24,6 no Python (177×)**, ainda com a visão em JSON, que é metade do tempo e 1.949 das 2.003 alocações por tradução (seção 3.7) |
| B5 | rede: ferramenta que exporta os pesos, a conta à mão, medição nas três máquinas | B0 | nota até 1e-5 do PyTorch; milissegundos por avaliação contra os 24 a 31 de hoje. **Pronto (09/12):** `exportar_rede.py` (recusa o que não conhece), `bot/src/net/`, `tests/fixtures/rede/` (3,4 MB); as 536 linhas conferem a 8,9e-6 (jogada, com a tolerância escalada da seção 3.4) e 7,7e-7 (valor); **1,2 a 1,4 ms por avaliação no PC (2,0 a 2,4 sem AVX2) contra 18 a 20 do PyTorch na mesma conta** (seção 4.5); Mac e Pi: comandos prontos, **a medir** |
| B6 | gravação `.npz` e `meta.json` | B0 | o Rust lê uma partida do Python, regrava, e o Python carrega arrays idênticos; um passo de treino roda. **Pronto (09/12):** `bot/src/{npz,record}.rs`; 9 partidas, 46 pedaços, 9.094 tensores com os bytes do `.npy` iguais aos do numpy, `meta.json` igual byte a byte, `np.load`, `NpzGame` e um passo de `train_gen1_npz` sobre o que o Rust regravou (seção 5) |
| B7 | sorteio do oculto e conhecimento público das cartas | M4, B0, B1 | mesmas mãos sorteadas que o Python, por semente. **Pronto (09/12):** `bot/src/determinize.rs`; 6.707 chamadas gravadas conferem (sorteio igual e gerador na mesma posição; seção 3.7); **64.770 sorteios por segundo contra 518 do Python (125×)**, sem memória que cresça; o `random` do servidor usa as escolhas do `RandomBot` |
| B8 | busca: árvore, descida, simulação, corte por rodadas, trava, nota de material | B2, B3, B7 | prova 1 da seção 3.5 |
| B9 | folha hybrid: fronteira estável, tradução de valor e rede | B4, B5, B8 | provas 2 e 3 da seção 3.5 |
| B10 | gerador: threads, retomar, partida ruim não derruba, teto de memória | B3(d), B6, B9 | portão de 30 em 60; partidas por hora contra o Python; uma geração curta treinada no Python |
| B11 | confrontos e bot ao vivo (prazo, threads, teto de nós) | B10 e o servidor | confronto Rust contra Rust reproduz as faixas do Python; pico de memória no Pi abaixo do teto |
| B12 | avaliador em lote na placa | decisão 7 | só se o gatilho disparar |

### O que anda em paralelo

- **Já, sem depender do motor:** nada mais: B0, B1, B2, B3, B4, B5, B6 e B7 estão prontos desde 09/12. Falta o B8 (a busca).
- **Depois de M1 (B2 pronto):** B3 e B4(b, c) lado a lado (feitos). B3 é a maior peça (2.275 linhas no Python) e dividiu bem em duas partes: as notas por tipo de pedido e os ensaios.
- **Caminho crítico:** (M1, M2, B2 e B3 prontos) → B8 → B9 → B10. A rede (B5) e a gravação (B6) ficaram prontas bem antes de serem necessárias, e foi de propósito: a rede era a peça com mais incerteza de desempenho, e deu 13 a 16 vezes o PyTorch num núcleo.
- **Com cada lote de heróis novos no motor:** a parte do herói na regra de bolso e partidas de conferência com ele.

## Não confirmado

- O tamanho do `State` do Rust em 3v3 (as contagens de peças e ligações das posições do B0 estão na seção 4.1).
- O que a busca faz ao detectar laço numa simulação.
- Falha do exportador ONNX propriamente dito (só o `torch.export` foi rodado) e desempenho de `tract` e `ort` na nossa rede.
- Binário do `ort` para o Pi (Linux aarch64).
- O que a página de status e os scripts de análise exigem do `meta.json`.
- Tempo da conta à mão no Mac M3 Pro e no Pi 4: no PC está medido (seção 4.5); nas outras duas máquinas os comandos estão prontos e o número **não foi medido**. O que se afirma delas é só que o mesmo código roda; não foi compilado para aarch64 aqui.
- Velocidade do motor Rust no caminho do bot: a partida aleatória inteira foi medida no B2 (193 partidas por segundo num núcleo, seção 3.7; a régua do motor em `docs/construcao.md`, "Régua de velocidade"), mas a regra de bolso (B3) e a tradução da folha (B4) estão medidas no Rust (seção 3.7); a busca e a folha completa (tradução mais rede) não, então todo ganho esperado nelas é estimativa até o B8 e o B9.
- Se algum efeito de carta tem receita que varia com o estado: nas 10 partidas do B0 (32 heróis em 1v1, 2v2 e 3v3) a gravação saiu **idêntica com e sem** esvaziar os três caches da regra de bolso, então não apareceu variação, mas isso não prova que não exista.
- A trava com 9 simulações foi medida em 2 rodadas de uma partida; a regra vem do código.

## Como medi

Scripts temporários, fora do git. Todos com `PYTHONHASHSEED=0`, `PYTHONPATH=<ref>/src`, `taskset -c 4-7,12-15 nice -n 19`, o Python 3.14.10 do `.venv` da referência, torch 2.14.0 com 1 thread.

| Medida | Como |
|---|---|
| Tempo real por peça e contador da trava | a configuração de `gen1_selfplay_npz --hybrid --iterations 9` com a h3-b, partida 2v2 seed 400002, 2 rodadas; cronômetros em volta de `ISMCTSStrategy.select`, `_rollout`, `HybridLeaf.evaluate`, `evaluate_stable_value`, `forward_stable_value`, `choose_planning`, `choose_input`, `_choose_upgrade`, `record_boundary` e `determinize`; a trava embrulhada para contar favoritas empatadas e visitas |
| Tempo por camada | a mesma partida, 1 rodada, com `cProfile`; tempo próprio somado por pasta do código. Sem o perfilador, a mesma rodada: 153,7 s |
| Cópia do `State` no Rust | programa à parte que carrega os 368 pontos de retomada da primeira partida de `tests/fixtures/traces/arien-brogan-4-13.jsonl.gz` e copia cada um 2.000 vezes, contando alocações |
| Etapas da tradução e da rede, tamanhos, `PYTHONHASHSEED`, `torch.export` | 105 posições de valor e 145 de jogada de uma partida 2v2 da regra de bolso; a mesma partida com as duas sementes de hash |
| Ensaio de upgrade e cópias | partida 3v3 só de regra de bolso, seed 400123, com contadores |
| Memória dos processos | `ps` nos processos da d2b e do servidor 8018 em 07/12, 15h45 |
| Partida 1v1 pelo gerador de produção | `gen1_selfplay_npz --heuristic --formats 1v1 --pool Arien,Brogan --games 1`, seed 990000 |
| Parada antes de um passo (M2, 09/12, versão 3) | o `examples/regua.rs` do motor (`--secs 8`, e `--mesa`) compilado de um `git archive` da `origin/main` (o "antes") e da árvore com a mudança (o "depois"), os dois binários se alternando no cpu 5, 3 rodadas de cada; `docs/construcao.md`, "Régua de velocidade" |
| Régua do planejamento (B3a, 09/12, versão 4) | `bot/tests/guided.rs planning_ruler` (Rust, cpu 4, 7 passadas) e `tools/conferencia/bot/regua.py --grupo planejamento --passadas 3` (Python, cpu 6), as 629 decisões de planejamento das 12 partidas da regra de bolso, com a máquina carregada pela geração; detalhes na seção 3.7 |
| Régua da regra de bolso inteira (B3, 09/12, versão 6) | `bot/examples/regua.rs --regra` (Rust, cpu 5, 3 medidas de 15 s) e `tools/conferencia/bot/regua.py --grupo regra` (Python, cpu 6, uma passada das 16 partidas, `/usr/bin/time -v` para a memória), com a máquina carregada; detalhes na seção 3.7 |
| Régua do bot aleatório (B2, 09/12, versão 3) | `bot/examples/regua.rs` (Rust, 10 s em volta das 9 partidas, cpu 5) e `tools/conferencia/bot/regua.py --grupo aleatorio --passadas 3` (Python, cpu 5), com a máquina carregada pela geração; detalhes na seção 3.7 |
| Régua da rede (B5, 09/12, versão 5) | `bot/examples/regua_rede.rs` (Rust, 3 s por grupo, cpu 5, alternando os binários em 5 rodadas, valendo a menor média de passada) e `tools/conferencia/bot/regua_rede.py` (PyTorch, `torch.set_num_threads(1)`, `torch.inference_mode`, mesmas 536 linhas), com a geração rodando nas outras cpus; detalhes na seção 4.5 |
| Material do B0 e régua do Python (09/12, versão 2) | `tools/conferencia/bot/regravar_bot.sh` (gravadores) e `regua.py` (um processo por núcleo, cpus 4 a 7, com a máquina carregada pela geração e carga média perto de 18); detalhes na seção 3.7 |
