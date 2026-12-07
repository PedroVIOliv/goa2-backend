# Construção do motor

Onde a construção está, o que já confere com o Python e o que vem depois. O porquê das decisões fica nos tickets do mapa (`.scratch/motor-rust/`).

## Como conferimos

Todo pedaço do Rust é comparado com o motor de referência (`ludoroo-ai`), sem confiar em leitura de código:

- **Fotos** (`tools/conferencia/`, rodados com o Python da referência; o comando está no topo de cada script):
  - `dump_board.py`: tabuleiros;
  - `py_values.py`: valores internos do CPython que o Rust imita;
  - `export_heroes.py`: dados dos heróis (`data/heroes.json`);
  - `trace_games.py`: partidas gravadas; `regravar_fixtures.py` regrava todas as fixtures (a lista delas está no script; heróis novos entram lá).
- **Partidas gravadas** (`tests/fixtures/traces/*.jsonl.gz`): a cada decisão, o resumo do estado, as opções oferecidas (em ordem canônica) e a escolha. O Rust refaz seguindo as mesmas escolhas e tem de chegar às mesmas ofertas e aos mesmos resumos. Desde 07/12 cada decisão guarda também os `events` (os `GameEvent` emitidos desde a decisão anterior, completos e na ordem, antes do filtro por jogador) e, nas `input`, o `request` (o `to_dict()` que o frontend recebe, com o `prompt`); o teste Rust ainda não os compara. "X de M decisões" conta as que concordaram (resumo e ofertas); a que foi respondida antes de um "não portado" conta.
- **Pontos de retomada** (`points` em cada partida gravada; carregador em `src/snapshot.rs`): fotos completas do estado, com a pilha de passos vazia, em dois momentos:
  - **começo de turno**: a primeira decisão de planejamento de cada turno (`round_start` no turno 1, `turn_start` nos outros; na rodada 1, a criação). Quem está sem carta já pode ter passado;
  - **fim do turno 4**: a entrada de `start_end_phase` no Python, quando o `FindNextActorStep` já saiu da pilha, os efeitos do turno já expiraram e o `EndPhaseStep` ainda não entrou. O Rust carrega a foto e chama o seu `phases::start_end_phase`.

  Cada ponto é refeito sozinho até o ponto seguinte (um trecho). Ao chegar a um começo de turno, o estado inteiro do Rust é comparado com a foto (o `Debug` do `State`). O que o `State` ainda não representa (efeito ativo, marcador, contexto não vazio, ficha no tabuleiro...) vai na lista `unsupported` da foto, e o ponto é pulado com aviso. A foto da criação carregada tem de dar o mesmo `State` de `create_game` (23 criações e as partidas).
- `cargo test --release` roda tudo, sempre nas cpus livres: `taskset -c 4-7,12-15 nice -n 19`.

## Feito e conferido

| Peça | Arquivo | Conferência |
|---|---|---|
| Tabuleiro: casas numeradas, vizinhas, zonas, nascimentos, faixas | `src/board.rs` | os 6 mapas, casa a casa |
| Ordem de `set` do CPython e `random.Random` (moeda, minas) | `src/py.rs` | valores do CPython 3.14 |
| Dados dos heróis | `src/data.rs` | lidos do JSON exportado |
| O que cada efeito implementa (ganchos, passivas, auras) | `src/effects.rs`, `data/effects.json` | exportado do Python |
| Estado e criação da partida | `src/state.rs` | 23 criações: 1v1 a 5v5, 5 mapas, 2 faixas |
| Pilha de passos, contexto, pedidos, aborto | `src/engine.rs` | partidas gravadas |
| Planejamento, revelação, iniciativa, desempate, fim do turno | `src/phases.rs`, `src/steps.rs` | partidas gravadas |
| Menu de ação (`ResolveCardStep`) com o ensaio | `src/steps.rs`, `src/probe.rs` | partidas gravadas |
| Movimento e viagem rápida: casas alcançáveis, filtros de casa, seleção de casa | `src/rules.rs`, `src/filters.rs`, `src/steps.rs` | partidas gravadas |
| Pontos de retomada: `State` a partir da foto do Python | `src/snapshot.rs` | foto da criação = `create_game`; resumo de cada foto |
| Fim da rodada: batalha de lacaios com escolha do time, empurrão de onda (uma faixa) com deslocamento dos que não nascem, cartas voltando, subir de nível, moeda de consolo, upgrades | `src/end_phase.rs` | 129 trechos "fim do turno 4 → turno seguinte" com o `State` inteiro igual, 2 deles até o fim da partida |
| Renascimento (`RespawnHeroStep`) | `src/end_phase.rs` | ofertas de `CHOOSE_RESPAWN` e `CHOOSE_RESPAWN_HEX` (1 caso) |

Também conferidos pelas partidas gravadas: combate (ataque, reação com carta de defesa, modificador dos lacaios, imunidade do lacaio pesado, derrota com moedas e vidas, fim de jogo), efeitos ativos (`src/active.rs`), as 36 cartas de Arien e Brogan (`src/effects/`, passos novos em `src/card_steps.rs`), a passiva da Living Tsunami e a volta do lacaio à zona.

**Até onde a conferência chega (07/12):** Arien × Brogan está completo. As 18 partidas gravadas batem inteiras, decisão a decisão, até o fim: 13 longas (sementes 1-13) e 5 rápidas com os lados trocados. São 4.236 trechos, todos chegam ao ponto seguinte com o estado igual, nenhum pulado, e nenhum "não portado" é atingido.

Ainda não exercitados em partida (só no ensaio): a escolha atrás do alvo no `dangerous_current`, o ganho de moedas de `war_drummer`/`master_skald` (precisa de aliado; no 1v1 não há) e o `rogue_wave`.

## Como o código segue o Python

- Cada passo é uma variante de `steps::Step` com o nome da classe do Python sem o `Step`. O comentário aponta o arquivo da referência.
- Os campos de `GameStep` ficam em `engine::Base`: `pending` (`pending_input`), `optional` (`not is_mandatory`), `active_if` e `skip_if`.
- Cada filtro é uma variante de `filters::Filter`. `bind` prepara uma vez por seleção, `Bound::check` responde por candidato.
- O contexto é `engine::Ctx`, com chaves `&'static str` iguais às do Python e valores `engine::Val`. `Val::None` é a chave presente com `None`.
- O ensaio roda numa cópia do estado com `probe_depth + 1` (no Python a profundidade fica fora do estado).
- Evento público vira `StepResult::event = true`: o ensaio para no primeiro, então todo passo que emite `GameEvent` no Python tem de marcar.
- Tipo de efeito que nenhuma carta portada cria (topologia, barreira, LOS_BLOCKER, PRE_ACTION_*, CONTROL_NEXT_ACTION...) para com "não portado" onde é consultado (`active::has_type`), em vez de ganhar campos que ninguém preenche.

## Armadilhas já encontradas

- **Números dos lacaios:** o Python os cria percorrendo o conjunto `Zone.hexes`, e a ordem de um `set` vem do hash e da tabela interna do CPython. `py::set_order` imita essa ordem exatamente.
- **Números das fichas:** as 35 fichas ganham número antes dos lacaios, na ordem do `TokenType`. As 4 minas recebem números juntas, com os tipos embaralhados por `random.Random("goa2:mine-supply:<semente>")`.
- **Nascimento por casa:** `Board.get_spawn_point` devolve o **primeiro** nascimento da lista naquela casa, e a casa guarda o **último**.
- **Quem age** (`current_actor_id`) pode ser um lacaio: a defesa põe o defensor como ator (`SetActorStep`).
- **Desempate de iniciativa:** a moeda só vira **depois** do turno do vencedor de um empate entre times. A ordem de `unresolved_hero_ids` é a ordem dos compromissos no planejamento, e a ordenação por iniciativa é estável.
- **Dois `_matches_affects_filter`:** o de `stats.py` (proteção de lacaio, AREA_STAT_MODIFIER) conta quem criou em FRIENDLY_UNITS; o de `validation_effects.py` (proibição, movimento, deslocamento) não, e sem time só ALL_UNITS passa. Por isso o Bulwark cria duas linhas (FRIENDLY_UNITS e SELF). `active.rs` tem os dois.
- **Efeito gasta número de entidade:** o id `eff_e_N` sai de `next_entity_id`.
- **`ConfirmResolutionStep`** pede um `CHOOSE_ACTION` com a opção única `CONFIRM` ao fim de cada turno. É mais da metade das decisões gravadas.

## Régua de velocidade

Partidas aleatórias por segundo num núcleo (`tools/regua/`), Arien × Brogan, partida longa, forgotten_island, sementes 1-20:

| Data | Motor | Partidas/s | Rodadas/s | Decisões/s | Observação |
|---|---|---|---|---|---|
| 07/12/2026 | Python (`ludoroo-ai` `dc95744`, 3.14) | 0,788 | 39,8 | 1.125 | cpu 5; a gêmea (13) tinha ~9% de uso do RustRover |
| 07/12/2026 | Rust (`worktree-esqueleto` `8c529a5`, release) | 145,0 | 7.323 | 207.138 | ~184× o Python; cpu 5 a 98% para a régua, a gêmea (13) a 31% (outras sessões); 30 s, 218 passadas. Conferência do coordenador logo depois, com mais carga: 112,5 partidas/s |

Lances idênticos: as respostas do `RandomAgent(seed)` da régua do Python são gravadas por `tools/regua/record_answers.py` (`tests/fixtures/regua/arien-brogan.jsonl.gz`), e o Rust as refaz. A preparação, fora do tempo medido, confere a cada decisão o tipo do pedido, o número de opções e se a resposta está entre elas. No fim confere vencedor, rodada e resumo final. As 20 batem.

Rodar (da raiz do repo):
```
PATH=$HOME/.cargo/bin:$PATH taskset -c 4-7,12-15 nice -n 19 cargo build --release --example regua
/usr/bin/time -v taskset -c 5 target/release/examples/regua --secs 30
taskset -c 5 target/release/examples/regua --diag
```

Diagnósticos do Rust (07/12, `--diag`, média por ponto de decisão):
- copiar o estado: 1,07 µs;
- listar as opções: 3,66 µs;
- aplicar uma decisão até a próxima: 4,43 µs, com 37 alocações e 8,6 KB.

Memória de pico: 6 MB. O `State` tem 488 bytes no lugar, mais 4,4 KB em média no heap, em 34 blocos.

Gargalos anotados (sem otimizar ainda):
- listar as opções toma ~59% do tempo;
- o ensaio clona o estado inteiro para cada opção ensaiada, e cada decisão aloca quase o mesmo que uma cópia do `State`;
- não há perfil, porque o `perf` precisa de sudo neste PC.

O autogroup do kernel divide a cpu entre sessões e ignora o `nice`, então a régua imprime também a taxa por tempo de cpu e a fatia de cpu que teve.

## Próximo

1. **Passada de padrões Rust** (regra fundamental, `CLAUDE.md`): contexto com chaves tipadas, `cargo fmt` e `cargo clippy` sem avisos em tudo, `Result` na entrada de jogador, dados embutidos no binário, fundir `MoveUnit` e `MoveUnitFull`. A conferência tem de continuar inteira, e a régua mede antes e depois.
2. **O contrato com o frontend dentro do motor** (`docs/pesquisa/contrato-frontend.md`), antes dos heróis novos, para eles já nascerem certos:
   - os eventos de verdade (`GameEvent`: 38 tipos, 70 pontos de emissão), completos e na ordem, inclusive os de passos que abortaram; hoje o Rust só marca "houve evento";
   - o texto de cada pedido (o frontend reconhece pedidos pelo texto: "direction", "line of spaces") e o formato `to_dict` de cada tipo de pedido;
   - conferência de eventos e pedidos nas partidas gravadas.
3. **Servidor** com a mesma API REST e WebSocket do Python, para o frontend da main (contrato em `docs/pesquisa/contrato-frontend.md`). O jogo passa todo pelo WebSocket, com a visão inteira de cada jogador a cada mudança. Desfazer, rewind, log de replay e o resto do que é só do jogo ao vivo: liga/desliga por partida.
4. **Os outros 31 heróis** (30 jogáveis e a Cordelia; 566 efeitos), pelo plano de `docs/pesquisa/catalogo-dos-herois.md`:
   - a fundação primeiro, em 3 etapas feitas pelo arquiteto: (1) passos utilitários, filtros genéricos e ganchos de carta; (2) fichas no tabuleiro, efeito de fim de turno, lacaios e zonas; (3) ação aninhada, cartas em jogadas/baralho, marcadores, deslocamento em dupla;
   - depois 13 lotes de heróis para devs em paralelo; a etapa 1 libera os lotes 1, 2 e 13, a etapa 2 os 3, 4 e 12, a etapa 3 os 5 a 11;
   - cada herói já tem 2 partidas gravadas contra o Brogan em `tests/fixtures/traces/<herói>-brogan.jsonl.gz` (a da Razzle fica em `traces-pendentes/` até existir herói de várias peças). `tools/conferencia/catalogar_herois.py --hero Nome` dá a ficha do que falta.
   - pendências: essas partidas ainda não têm eventos nem textos de pedido (regravar com `regravar_fixtures.py`), e o teste lê todas as partidas de uma vez (15 s e muita memória; passar a ler uma por vez).
5. Compilar para o Raspberry Pi 4 (aarch64 Linux) e para o Mac (aarch64 macOS).
