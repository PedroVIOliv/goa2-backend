# Construção do motor

Onde a construção está, o que já confere com o Python e o que vem depois. O porquê das decisões fica nos tickets do mapa (`.scratch/motor-rust/`).

## Como conferimos

Todo pedaço do Rust é comparado com o motor de referência (`ludoroo-ai`), sem confiar em leitura de código:

- **Fotos** (`tools/conferencia/`, rodados com o Python da referência; o comando está no topo de cada script):
  - `dump_board.py`: tabuleiros;
  - `py_values.py`: valores internos do CPython que o Rust imita;
  - `export_heroes.py`: dados dos heróis (`data/heroes.json`);
  - `trace_games.py`: partidas gravadas.
- **Partidas gravadas** (`tests/fixtures/traces/*.jsonl.gz`): a cada decisão, o resumo do estado, as opções oferecidas (em ordem canônica) e a escolha. O Rust refaz seguindo as mesmas escolhas e tem de chegar às mesmas ofertas e aos mesmos resumos. "X de M decisões" conta as que concordaram (resumo e ofertas); a que foi respondida antes de um "não portado" conta.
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

Escrito e compilando, mas a conferência ainda não chega lá:
- combate (`src/combat.rs`): sequência de ataque, reação com carta de defesa, modificador dos lacaios, imunidade do lacaio pesado, derrota com moedas e vidas, fim de jogo;
- seleção de unidade com os filtros de time, tipo, identidade e imunidade;
- efeitos ativos (`src/active.rs`): modelo, `CreateEffectStep`, uma instância por carta, ativação no fim do turno da carta, expiração de turno (`end_turn`) e de rodada (`expire_effects`, `cleanup_stale_effects`, `expire_by_card`, para o fim da rodada chamar), e as consultas que só dependem do efeito (proibição de ação, teto de movimento, deslocamento, imunidade a ataque, IMMUNITY_ENEMY_ACTIONS, AREA_STAT_MODIFIER, DOUBLE_ITEMS, proteção de lacaio). As cartas de Brogan e Arien que criam efeitos já rodam no menu e nos trechos; a proteção de lacaio tem um teste próprio (`tests/active.rs`). As fotos do fim do turno 4 carregam os efeitos.
- volta do lacaio à zona de batalha (`ReturnMinionToZoneStep`, com `MoveUnit`/`PlaceUnit`): só acontece depois de um empurrão de carta.

**Até onde a conferência chega (07/12):** 2, 5 e 2 decisões nas 3 partidas Arien × Brogan desde o começo (na contagem antiga, 1, 4 e 1). Ela para nos efeitos das cartas (`onslaught`, `shield`), porque o menu ensaia toda carta de ataque ou habilidade. Trecho a trecho: 730 trechos (começo de cada turno e fim do turno 4), 48 pulados por efeito ativo; todos os de fim do turno 4 que carregam chegam ao turno seguinte com o estado igual (129); os de turno param nos efeitos de carta.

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

## Próximo

1. ~~Efeitos ativos~~ (feito; falta só o que cartas de outros heróis pedirem).
2. **Efeitos das mãos iniciais**, na ordem em que a conferência os pede:
   - Brogan: `onslaught`, `shield`, `bulwark`, `brutal_jab`, `mad_dash`;
   - Arien: `noble_blade`, `spell_break`, `dangerous_current`, `liquid_leap`, `aspiring_duelist`.
   
   Eles puxam passos novos: `RecordHexStep`, `PushUnitStep`, `RetrieveCardStep`, seleção de carta e de número (o número com rótulo também ensaia). E filtros novos: `OrFilter`, `InStraightLineFilter`, `StraightLinePathFilter`, `charge_anchor_filter` (diferença de regra da versão 12).
3. Os outros 24 efeitos de Arien e Brogan. Do fim da rodada falta o empurrão com várias faixas (`_resolve_multi_lane`) e o que depende de efeito ativo, ficha ou marcador (parado em "não portado").
4. Régua de velocidade do Rust contra o Python, no mesmo núcleo.
