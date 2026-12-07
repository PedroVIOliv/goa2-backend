# O bot no Rust: desenho

> Versão 1 · 07/12/2026 · primeira versão: o caminho quente medido no Python, o que portar, como conferir, a rede nos três alvos, a interface com o motor, as decisões e o plano em fatias.

Desenho da parte quente do bot no Rust (busca, regra de bolso, tradução da posição para a rede, a rede e a geração de partidas), antes de soltar devs nela.

**Fontes.** O código da referência (`/var/www/html/goa2/goa2-backend.wt/ludoroo-ai`, commit `dc95744`; caminhos `automata/...` e `goa2/...` são relativos a `src/` de lá), `docs/ia/bot-goa2-por-dentro.md` da referência, o motor Rust deste repositório no commit `4577b32` (outro agente está reorganizando `src/`, então os nomes Rust citados podem mudar) e os tickets 03, 05 e 07.

**Como medi.** Tudo no PC, nas cpus 4-7,12-15, com `nice 19`, enquanto a geração de produção ocupava as cpus 0-3,8-11. Os scripts ficaram fora do git; o que cada um faz está em "Como medi", no fim. O que não confirmei no código ou por medição está marcado **não confirmado**; o que é conta minha está marcado **estimativa**.

## Resumo

1. **Produção hoje** é o degrau 2: `gen1_selfplay_npz --hybrid --iterations 9 --parent runs/gen1/h3-b-model`. A cada lance, a busca roda 9 simulações de 2 rodadas com a regra de bolso jogando por todos, e a rede dá a nota no fim de cada uma.
2. **Onde o tempo vai (medido):** 94% na busca. Dentro dela, o motor avançando regras é ~38% do total, a regra de bolso ~32% (com o que ela pede ao motor) e a folha ~20% (tradução 10%, rede 7%). Gravar as linhas de treino é 3%.
3. **Achado sobre a produção:** com 9 simulações, a trava nunca deixa a busca contrariar a regra de bolso. Em 91 de 91 decisões medidas o lance ficou entre as favoritas da regra de bolso; em 53 delas a favorita era única e as 9 simulações não mudaram nada (decisão 4).
4. **Portar:** o laço da partida, a regra de bolso, a busca com a trava, o sorteio do oculto, a tradução, a conta da rede e a gravação. São cerca de 14 mil das 46 mil linhas de `src/automata`. **Fica no Python:** o treino, a definição da rede, as tabelas da tradução e os gravadores da conferência.
5. **Conferir:** com partidas gravadas pelo próprio gerador de produção (semente, lista de lances e tensores), que já sai em 1v1 Arien × Brogan. Regra de bolso e busca: lances idênticos, com o mesmo sorteio do Python. Tradução: tensores idênticos bit a bit. Rede: mesma nota com tolerância de 1e-5.
6. **Rede:** escrever a conta à mão no Rust, lendo os pesos de um arquivo simples. Roda igual nas três máquinas, não exige mexer no modelo Python e cabe com folga no Pi. Placa de vídeo só depois de medir.
7. **Formato de troca:** não muda. O Rust grava os mesmos `.npz` e o mesmo `meta.json`; o treino lê sem alteração.
8. **O motor precisa ganhar** quatro coisas para o bot: oferecer as opções na mesma ordem do Python, eventos como dado, parada antes de um passo e os números que acompanham cada pedido.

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
- Cópia do estado: 0,95 ms no Python (partida 3v3 da regra de bolso). No Rust de hoje, **894 ns e ~32 alocações** (1v1 Arien × Brogan, média de 368 pontos de retomada, pilha vazia).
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

No código, o bot entra como módulo `bot` do mesmo crate, com um binário para a geração. Separar em outro crate só se o tempo de compilação ou o peso das dependências incomodar.

## 3. Como conferir cada peça contra o Python

O estilo é o da conferência de regras: o Python grava, o Rust refaz e compara, decisão a decisão.

**O material já existe no formato de produção.** Desde 04/12 cada partida gerada guarda a semente, a lista de lances (`moves` no `meta.json`) e os tensores de cada linha. O gerador de produção aceita 1v1 Arien × Brogan, os dois heróis que o Rust já tem: gerei uma (`--heuristic --formats 1v1 --pool Arien,Brogan`, 16 rodadas, 501 lances, 351 linhas de jogada e 264 de valor, 30 s). Conforme os heróis forem portados, as partidas 2v2 e 3v3 já gravadas (h3, d2b) viram material sem jogar de novo, desde que tenham sido geradas com as mesmas regras e a mesma regra de bolso do commit conferido; as mais antigas servem só para a tradução.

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

Cuidado na gravação: a regra de bolso guarda, por id de efeito e para o processo inteiro, três respostas sobre a receita da carta (`_TARGET_RULE_EFFECTS`, `_COPY_EFFECTS`, `_PLAIN_TEXT_EFFECTS`, `heuristic_agent.py:1475`). Se a receita de algum efeito variar com o estado, o resultado depende das partidas anteriores do processo. Que algum efeito varie é **não confirmado**; o gravador limpa esses três no começo de cada partida, e uma diferença contra a produção vira achado.

### 3.3 Tradução: mesmos tensores, bit a bit

É possível, e é o que proponho exigir. A tradução não usa `hash()` do Python nem ordem de conjunto, o vocabulário é lista congelada e não há normalização: todo número vai direto. As contas com vírgula são quatro (média de nível e de moedas do time, vantagem na zona de batalha, progresso na faixa e a norma do hash de texto), feitas em 64 bits e convertidas para 32; divisão e raiz quadrada dão o mesmo resultado nos dois lados. O hash de texto é blake2b com a receita escrita no esquema do modelo.

O teste refaz a partida pela lista de lances, traduz cada raiz e cada fronteira e compara com a linha gravada, array por array. O que mais deve dar diferença não é a tradução em si, e sim o que vem antes: a visão por jogador (`goa2/domain/views.py:25`, 694 linhas, a mesma do frontend), a topologia e os números do pedido. Diferença ali é diferença de motor, e a mensagem do teste aponta o campo.

Peças com teste próprio, sem motor: o hash de texto para todos os ids de ação; os índices de vocabulário lidos do JSON; a ordenação de peças e ligações (ordem de texto por bytes); a numeração das cartas viradas.

### 3.4 Rede: mesma nota, com tolerância

Bit a bit não dá: a ordem das somas muda o último bit, e isso vale para qualquer forma de rodar a rede fora do PyTorch. O teste roda a conta do Rust sobre as entradas gravadas (as próprias linhas `.npz`) e exige diferença de até 1e-5 contra a saída do PyTorch, nas duas cabeças. A nota entra na busca só como média de simulações; ela só muda um lance quando duas opções empatadas na regra de bolso ficam com notas quase iguais.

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

## 4. A rede nos três alvos

### 4.1 O que a rede é

h3-b: 846.378 números (3,5 MB), todos em 32 bits. Uma rede de grafo: cada peça e cada ligação vira um vetor de 64, duas rodadas de troca de mensagens pelas ligações, um resumo de 128 e duas cabeças (jogadas e quem ganha). Só o caminho de "quem ganha", o único que a busca hybrid usa, são 767.209. Operações: multiplicação de matriz, ReLU, tabela de consulta, soma por destino, média, tanh. Nenhuma camada de atenção ou de normalização.

Uma posição 2v2 tem ~640 peças (572 são casas do mapa) e ~3.700 ligações (3.473 fixas do mapa). O 3v3 não foi medido.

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

Um atalho que a opção A permite (**estimativa**, a medir): a primeira conta de cada ligação é linear em três partes (origem, destino, ligação). Dá para fazer a parte da origem e a do destino uma vez por peça e só somar por ligação. Nas ligações de vizinhança isso troca ~40 milhões de multiplicações por ~5 milhões em cada camada. É a mesma matemática com arredondamento diferente no último bit.

### 4.4 Orçamento de memória no Pi

O Pi tem 1 GB para o sistema inteiro. Proposta: o processo do servidor com os bots fica em **até 200 MB**, medido por um teste que joga uma partida 3v3 de bots e lê o pico de memória.

| Item | Tamanho | Base |
|---|---|---|
| Pesos da rede | 3,5 MB | medido (arquivo `weights.pt`) |
| Rascunho da rede por thread | ~3 MB | **estimativa**: vetores de 64 para ~640 peças e ~3.700 ligações, duas camadas |
| Estados copiados por thread | abaixo de 1 MB | **estimativa**; o tamanho do `State` em 3v3 não foi medido |
| Árvore de busca por thread | teto fixo de nós | a árvore é descartada a cada decisão; o teto é o número de simulações vezes a profundidade |
| 4 threads de busca | ~20 MB | soma dos três acima |
| Dados fixos (heróis, mapas, efeitos, binário) | dezenas de MB | **não confirmado** |

Regras que saem daqui: a árvore tem número máximo de nós, alocado uma vez; a busca por prazo tem também um teto de simulações; nenhum cache cresce sem limite (os do Python que não têm teto estão listados na seção 6). Para comparar: um processo de busca do Python ocupa 400 a 580 MB.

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

## 6. A interface entre o motor e o bot no Rust

### 6.1 O que o bot precisa do motor

| Necessidade | Quem usa | No Rust hoje | O que falta |
|---|---|---|---|
| Copiar o estado | busca (1 por decisão, 1 por simulação, até 1 por folha), ensaios | `State: Clone`, 894 ns e ~32 alocações | nada para começar; ver 6.2 |
| Listar as opções | todos | `State::request` (tipo, jogador, opções, pode pular) e a mão no planejamento | **a mesma ordem do Python** (3.1) |
| Números do pedido | tradução (tabela v4), regra de bolso, frontend | não existem | valor do ataque, defesa necessária, modificador dos lacaios; por opção, o valor da ação e a defesa com e sem bônus |
| Aplicar e avançar | todos | `commit_card`, `pass_turn`, `submit_input`, `process_stack` | uma função "avance até a próxima decisão" pública |
| Parar antes de um passo | fronteira estável, `_play_out`, `_rehearse_defense`, folha | não existe | `process_stack` com uma condição de parada sobre o passo do topo |
| Eventos como dado | `_play_out` (soma o que aconteceu), servidor | só "houve evento" (`StepResult::event`) | tipo, autor, alvo e valor; desligado, não custa nada |
| Ensaio do motor | menu de ação | `probe::choice_does_something` | nada |
| Ler a receita da carta | regra de bolso (3 pontos constroem, 2 leem a pilha, 6 funções interpretam) | os efeitos devolvem `Vec<Frame>` de `Step` e `Filter`, que são dados | acesso público ao alcance e aos filtros do ataque, à chave de saída, ao tipo e à obrigatoriedade da seleção, ao limite do filtro de alcance; resolver um passo isolado numa cópia |
| Consultas de regra | regra de bolso | parte em `rules.rs`, `filters.rs`, `active.rs` | `can_perform_action_on_card`, casas alcançáveis, zonas seguras da viagem rápida, imunidade, alvo válido, valores calculados da carta, distância com topologia, iniciativa invertida, janela da segunda carta |
| Informação oculta | sorteio do oculto, tradução | cartas viradas no estado | `uncommit_card`; cartas reveladas para sempre; as hipóteses de mão (`card_knowledge`); a regra "o que o herói X vê", uma só para a tradução e para a visão do frontend |
| Topo da pilha | busca, fronteira estável | `State::stack` | tipo do passo, se espera resposta, se seria pulado |
| Sem pânico | geração e jogo ao vivo | `not_ported!` é `panic` | o bot só joga heróis completos; a geração isola cada partida, e uma partida que quebra é registrada e pulada |

O ticket 07 perguntava se a receita continuaria legível. Na forma atual do Rust continua: um efeito é uma função que monta a lista de passos com os filtros dentro (`src/effects/arien.rs`).

O que a regra de bolso faz no Python e muda de forma no Rust:
- Ela escreve no estado vivo e desfaz (`current_actor_id`, `heuristic_agent.py:447`, `:1573`) e resolve passos de seleção no estado vivo com um contexto de rascunho (`:1692`). No Rust, com cópia de 1 microssegundo, faz na cópia.
- Ela reconhece situações por texto: três frases de pedido, nomes de classe de passo, chaves de metadados. No Rust viram tipos.
- Listas fixas de cartas por id (`_PIECE_CARDS`, `_ENEMY_CONDITION_SKILLS` com 22 cartas, as cartas de abertura) e duas consultas de herói (`is_enraged`, `active_runes`). São portadas junto com o herói: "herói pronto" passa a incluir a parte dele na regra de bolso.
- Caches sem teto: distâncias até a zona de batalha por mapa (`:1442`) e os três por id de efeito (`:1475`). No Rust, tabelas calculadas uma vez por mapa e por carta, de tamanho fixo.
- A busca detecta laço serializando o estado em JSON (`engine.py:369`). No Rust, um resumo numérico do estado. O que a busca faz ao detectar o laço não li em detalhe: **não confirmado**.

### 6.2 O que isso pede de desempenho

- **Cópia.** Uma simulação faz ~41 cópias; a 894 ns são ~37 microssegundos, contra 0,30 s da simulação inteira no Python. A cópia de hoje já não é o gargalo. O estado plano e sem alocação (ticket 03) vira otimização com número antes e depois, não pré-requisito.
- **Régua do bot.** Além das partidas aleatórias por segundo: partidas da regra de bolso por segundo num núcleo e simulações de 2 rodadas por segundo, contra o Python no mesmo núcleo, com os mesmos lances.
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

Cada fatia tem um teste de conferência que diz quando acabou. Hoje só Arien × Brogan estão no motor, então todo material de conferência é 1v1 com esses dois até mais heróis chegarem; a geração de produção (2v2 e 3v3, 32 heróis) só troca para o Rust quando os 32 estiverem portados.

### Fatias do motor (bloqueiam o bot)

| Fatia | Entrega | Pronta quando |
|---|---|---|
| M1 | opções na mesma ordem do Python | a conferência de regras compara a ordem crua nas 18 partidas gravadas |
| M2 | parada antes de um passo e eventos como dado, desligáveis | um teste para num passo escolhido; a régua não piora com eventos desligados |
| M3 | pedido com os números que o Python manda junto | os números batem com os gravados em cada decisão |
| M4 | consultas públicas para o bot (seção 6.1) e `uncommit_card` | usadas pela fatia B3 sem acesso a campo privado |

M1 a M3 também servem ao servidor (ordem do menu, eventos e números do pedido vão para o frontend).

### Fatias do bot

| Fatia | Entrega | Depende de | Pronta quando |
|---|---|---|---|
| B0 | gravadores Python: partidas da regra de bolso com notas e sorteios; partidas hybrid com árvore por decisão e notas das folhas; entradas e saídas da rede | nada | material 1v1 Arien × Brogan versionado em `tests/fixtures/` |
| B1 | sorteio do Python completo: semente de 256 bits, `random`, `choice`, `sample`, `getrandbits` | nada | valores iguais aos do CPython 3.14 |
| B2 | laço da partida, condutor e bot aleatório | M1, B1 | partidas aleatórias saem iguais às do Python sem receber os lances; régua de partidas aleatórias por segundo |
| B3 | regra de bolso, em quatro partes: (a) nota das cartas e leitura da receita, (b) nota das opções por tipo de pedido, (c) ensaios, (d) upgrade | M1 a M4, B0, B1, B2 | modo guiado e depois modo solto (3.2); régua de partidas da regra de bolso por segundo |
| B4 | tradução: (a) números a partir do esquema JSON e hash de texto, (b) visão do jogador e grafo, (c) candidatos da decisão | (a) nada; (b) e (c) M1, M3, B0 | tensores idênticos às linhas gravadas |
| B5 | rede: ferramenta que exporta os pesos, a conta à mão, medição nas três máquinas | B0 | nota até 1e-5 do PyTorch; milissegundos por avaliação contra os 24 a 31 de hoje |
| B6 | gravação `.npz` e `meta.json` | B0 | o Rust lê uma partida do Python, regrava, e o Python carrega arrays idênticos; um passo de treino roda |
| B7 | sorteio do oculto e conhecimento público das cartas | M4, B0, B1 | mesmas mãos sorteadas que o Python, por semente |
| B8 | busca: árvore, descida, simulação, corte por rodadas, trava, nota de material | B2, B3, B7 | prova 1 da seção 3.5 |
| B9 | folha hybrid: fronteira estável, tradução de valor e rede | B4, B5, B8 | provas 2 e 3 da seção 3.5 |
| B10 | gerador: threads, retomar, partida ruim não derruba, teto de memória | B3(d), B6, B9 | portão de 30 em 60; partidas por hora contra o Python; uma geração curta treinada no Python |
| B11 | confrontos e bot ao vivo (prazo, threads, teto de nós) | B10 e o servidor | confronto Rust contra Rust reproduz as faixas do Python; pico de memória no Pi abaixo do teto |
| B12 | avaliador em lote na placa | decisão 7 | só se o gatilho disparar |

### O que anda em paralelo

- **Já, sem depender do motor:** B0, B1, B4(a), B5 e B6. Cinco frentes pequenas; B0 destrava todas as outras.
- **Depois de M1:** B2, e em seguida B3 e B4(b, c) lado a lado. B3 é a maior peça (2.275 linhas no Python) e divide bem em duas pessoas depois da parte (a): uma nas notas por tipo de pedido, outra nos ensaios.
- **Caminho crítico:** M1 e M2 → B2 → B3 → B8 → B9 → B10. A rede (B5) e a gravação (B6) ficam prontas bem antes de serem necessárias, e é de propósito: a rede é a peça com mais incerteza de desempenho.
- **Com cada lote de heróis novos no motor:** a parte do herói na regra de bolso e partidas de conferência com ele.

## Não confirmado

- Contagens de peças e ligações em 3v3, e o tamanho do `State` do Rust em 3v3.
- Se a receita de algum efeito varia com o estado (o que tornaria os caches por efeito da regra de bolso dependentes das partidas anteriores).
- O que a busca faz ao detectar laço numa simulação.
- Falha do exportador ONNX propriamente dito (só o `torch.export` foi rodado) e desempenho de `tract` e `ort` na nossa rede.
- Binário do `ort` para o Pi (Linux aarch64).
- O que a página de status e os scripts de análise exigem do `meta.json`.
- Tempo da conta à mão em qualquer das três máquinas: só há a linha de base do PyTorch no PC.
- Velocidade do motor Rust: a régua ainda não foi medida (`docs/construcao.md`, item 2 de "Próximo"), então todo ganho esperado no bot é estimativa.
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
