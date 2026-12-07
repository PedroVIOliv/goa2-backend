# Construção do motor

Onde a construção está, o que já confere com o Python e o que vem depois. O porquê das decisões fica nos tickets do mapa (`.scratch/motor-rust/`).

## Como conferimos

Todo pedaço do Rust é comparado com o motor de referência (`ludoroo-ai`), sem confiar em leitura de código:

- **Fotos** (`tools/conferencia/`, rodados com o Python da referência; o comando está no topo de cada script):
  - `dump_board.py`: tabuleiros;
  - `py_values.py`: valores internos do CPython que o Rust imita;
  - `export_heroes.py`: dados dos heróis (`data/heroes.json`);
  - `trace_games.py`: partidas gravadas.
- **Partidas gravadas** (`tests/fixtures/traces/*.jsonl.gz`): a cada decisão, o resumo do estado, as opções oferecidas (em ordem canônica) e a escolha. O Rust refaz seguindo as mesmas escolhas e tem de chegar às mesmas ofertas e aos mesmos resumos.
- `cargo test --release` roda tudo, sempre nas cpus livres: `taskset -c 4-7,12-15 nice -n 19`.

## Feito e conferido

| Peça | Arquivo | Conferência |
|---|---|---|
| Tabuleiro: casas numeradas, vizinhas, zonas, nascimentos, faixas | `src/board.rs` | os 6 mapas, casa a casa |
| Ordem de `set` do CPython e `random.Random` (moeda, minas) | `src/py.rs` | valores do CPython 3.14 |
| Dados dos heróis | `src/data.rs` | lidos do JSON exportado |
| Estado e criação da partida | `src/state.rs` | 23 criações: 1v1 a 5v5, 5 mapas, 2 faixas |

## Armadilhas já encontradas

- **Números dos lacaios:** o Python os cria percorrendo o conjunto `Zone.hexes`, e a ordem de um `set` vem do hash e da tabela interna do CPython. `py::set_order` imita essa ordem exatamente.
- **Números das fichas:** as 35 fichas ganham número antes dos lacaios, na ordem do `TokenType`. As 4 minas recebem números juntas, com os tipos embaralhados por `random.Random("goa2:mine-supply:<semente>")`.
- **Nascimento por casa:** `Board.get_spawn_point` devolve o **primeiro** nascimento da lista naquela casa, e a casa guarda o **último**.

## Régua de velocidade

Partidas aleatórias por segundo num núcleo (`tools/regua/`), Arien × Brogan, partida longa, forgotten_island, sementes 1-20:

| Data | Motor | Partidas/s | Rodadas/s | Decisões/s | Observação |
|---|---|---|---|---|---|
| 07/12/2026 | Python (`ludoroo-ai` `dc95744`, 3.14) | 0,788 | 39,8 | 1.125 | cpu 5; a gêmea (13) tinha ~9% de uso do RustRover |

## Próximo

1. Fluxo do turno: planejamento, revelação, resolução, escolha da ação (`CHOOSE_ACTION`), fim do turno e da rodada. A conferência passa a andar decisão a decisão nas partidas Arien × Brogan e diz até onde o Rust concorda; o que ainda não foi portado para com "não portado: X", nunca com um palpite.
   - **O primeiro `CHOOSE_ACTION` já puxa um núcleo inteiro** (`ResolveCardStep`, `steps/cards.py:725`):
     - `validator.can_perform_action`;
     - viagem rápida com zona segura;
     - valores calculados (`stats.py:get_computed_stat`: itens, `AREA_STAT_MODIFIER`, `BASIC_ACTION_STAT_BONUS`, auras das cartas, marcadores);
     - o ensaio (`probe.choice_does_something`) das opções de ataque e habilidade, que roda os efeitos das cartas numa cópia.
     
     Ou seja: efeitos ativos, a API de efeito de carta, filtros e o passo `Select` entram juntos.
   - **Desempate de iniciativa** (`ResolveTieBreakerStep`, `steps/selection.py`): a moeda só vira **depois** do turno do vencedor de um empate entre times. A ordem de `unresolved_hero_ids` é a ordem dos compromissos no planejamento, e a ordenação por iniciativa é estável.
2. Pilha de passos e os passos da ação básica: mover, atacar, defender, segurar, viagem rápida, limpar.
3. Os 34 efeitos de Arien e Brogan.
4. Régua de velocidade: partidas aleatórias por segundo contra o Python, no mesmo núcleo.
