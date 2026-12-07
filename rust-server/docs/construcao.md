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
- `cargo test --release` roda tudo, sempre nas cpus livres: `taskset -c 4-7,12-15 nice -n 19`. Antes de cada commit também: `cargo fmt` e `cargo clippy --all-targets -- -D warnings` sem avisos (exceção a um lint só com `#[allow]` local e o porquê num comentário).

## Feito e conferido

| Peça | Arquivo | Conferência |
|---|---|---|
| Tabuleiro: casas numeradas, vizinhas, zonas, nascimentos, faixas | `src/board.rs` | os 6 mapas, casa a casa |
| Ordem de `set` do CPython e `random.Random` (moeda, minas) | `src/py.rs` | valores do CPython 3.14 |
| Dados dos heróis, embutidos no binário | `src/data.rs` | lidos do JSON exportado |
| O que cada efeito implementa (ganchos, passivas, auras) | `src/effects/mod.rs`, `data/effects.json` | exportado do Python |
| Estado e criação da partida | `src/state.rs` | 23 criações: 1v1 a 5v5, 5 mapas, 2 faixas |
| Pilha de passos, contexto, pedidos, aborto | `src/engine.rs`, `src/context.rs` | partidas gravadas |
| Entrada de jogador inválida como `Err`, sem mudar o estado; herói pronto para jogar | `src/error.rs`, `src/engine.rs`, `src/phases.rs` | `tests/input.rs` |
| Planejamento, revelação, iniciativa, desempate, fim do turno | `src/phases.rs`, `src/steps.rs` | partidas gravadas |
| Menu de ação (`ResolveCardStep`) com o ensaio | `src/steps.rs`, `src/probe.rs` | partidas gravadas |
| Movimento e viagem rápida: casas alcançáveis, filtros de casa, seleção de casa | `src/rules.rs`, `src/filters.rs`, `src/steps.rs` | partidas gravadas |
| Pontos de retomada: `State` a partir da foto do Python | `src/snapshot.rs` | foto da criação = `create_game`; resumo de cada foto |
| Fim da rodada: batalha de lacaios com escolha do time, empurrão de onda (uma faixa) com deslocamento dos que não nascem, cartas voltando, subir de nível, moeda de consolo, upgrades | `src/end_phase.rs` | 129 trechos "fim do turno 4 → turno seguinte" com o `State` inteiro igual, 2 deles até o fim da partida |
| Renascimento (`RespawnHeroStep`) | `src/end_phase.rs` | ofertas de `CHOOSE_RESPAWN` e `CHOOSE_RESPAWN_HEX` (1 caso) |

Também conferidos pelas partidas gravadas: combate (ataque, reação com carta de defesa, modificador dos lacaios, imunidade do lacaio pesado, derrota com moedas e vidas, fim de jogo), efeitos ativos (`src/active.rs`), as 36 cartas de Arien e Brogan (`src/effects/`, passos novos em `src/card_steps.rs`), a passiva da Living Tsunami e a volta do lacaio à zona.

**Até onde a conferência chega (07/12):** Arien × Brogan está completo. As 18 partidas gravadas batem inteiras, decisão a decisão, até o fim: 13 longas (sementes 1-13) e 5 rápidas com os lados trocados. São 4.236 trechos, todos chegam ao ponto seguinte com o estado igual, nenhum pulado, e nenhum "não portado" é atingido.

Ainda não exercitados em partida (só no ensaio): a escolha atrás do alvo no `dangerous_current`, o ganho de moedas de `war_drummer`/`master_skald` (precisa de aliado; no 1v1 não há) e o `rogue_wave`.

## Como o código está organizado

O Python é o juiz das regras; a forma é Rust (regra fundamental do `CLAUDE.md`). Quem porta um herói copia a forma de `src/effects/arien.rs` e `src/effects/brogan.rs`.

### Onde fica cada coisa

| Arquivo | O que tem |
|---|---|
| `src/context.rs` | O contexto de execução: as chaves (`Key`), os valores (`Val`) e o `Ctx` |
| `src/engine.rs` | A pilha de passos (`Frame`, `Base`, `StepResult`, `process_stack`), os pedidos (`Request`, `ReqKind`, `Sel`, `Choice`), a porta de entrada (`submit_input`), `UnitRef`/`HeroRef`/`CardRef` e o `not_ported!` |
| `src/steps.rs` | O enum `Step` com o despacho (`Step::resolve`), o `SelectStep`, o turno e o menu de ação |
| `src/card_steps.rs` | Os passos que as cartas pedem: `MoveUnit`, empurrar, trocar, descartar, repetir, passivas |
| `src/combat.rs`, `src/end_phase.rs`, `src/phases.rs` | Ataque e defesa; fim da rodada e renascimento; planejamento e ordem dos turnos |
| `src/active.rs` | Efeitos ativos |
| `src/filters.rs`, `src/rules.rs`, `src/probe.rs` | Filtros de candidatos; regras soltas (valores, movimento, proibições); o ensaio |
| `src/effects/mod.rs` | A tabela de efeitos, o trait `HeroEffects`, a lista `HEROES`, o prelúdio e os atalhos das cartas |
| `src/effects/<herói>.rs` | As cartas de um herói |
| `src/data.rs`, `src/board.rs` | Heróis e mapas, embutidos no binário |
| `src/error.rs` | `InputError`, `DataError`, `SetupError` |
| `src/snapshot.rs`, `src/py.rs` | Ferramentas da conferência (fotos do Python) e as imitações do CPython |

### Tipos em vez de texto

- **Chave do contexto:** `Key` (enum de um byte). Chave nova, do motor ou de uma carta, é uma linha em `keys!` (`src/context.rs`) com o nome do Python ao lado: `PushTargetId = "push_target_id",`. `Key::as_str()` devolve o nome do Python, para mensagens.
- **Valor do contexto:** `Val` continua dinâmico, porque a mesma chave de carta guarda unidade, casa, carta ou número. `Val::None` é a chave presente com `None`.
- **O par `x_id`/`x_key` do Python** é um tipo só:
  - `UnitRef::Actor` (nenhum dos dois: quem age), `UnitRef::Id(e)` (`unit_id`), `UnitRef::Key(k)` (`unit_key`; sem valor no contexto, quem age);
  - `HeroRef::Id(h)` / `HeroRef::Key(k)`;
  - `CardRef::Id(c)` / `CardRef::Key(k)`.
- **Gatilho de passiva:** `Trigger`. **Resposta de texto fixo:** `Choice` (`Choice::as_str()` dá "CONFIRM", "SKIP"...). **Tipo de pedido:** `ReqKind`.
- **Ids numéricos:** herói `u8` (índice em `Game::heroes`), `CardId`, `EntityId`, `TileId`.
- O id do efeito (`"brutal_jab"`) é o único texto que sobra. Ele vem dos dados e é comparado uma vez, ao montar os passos da carta.

### Como escrever uma carta

1. Crie `src/effects/<herói>.rs` com `use super::prelude::*;`, um `struct` vazio (`pub struct Brogan;`, com `#[derive(Debug)]`) e `impl HeroEffects for Brogan`.
2. Registre o herói em `HEROES` (`src/effects/mod.rs`): o módulo do Python (`"brogan_effects"`), o `struct` e `false`. O `false` vira `true` quando a conferência do herói fechar (ver `not_ported!` abaixo).
3. Cada gancho do `CardEffect` do Python é uma função do trait, com um `match` no id do efeito. `None` quer dizer "este herói não tem (ou ainda não portou) o efeito":
   - `steps` é o `build_steps`;
   - `defense_steps` é o `build_defense_steps`;
   - `passive_steps` é o `get_passive_steps`.
4. Os argumentos de `build_steps(state, hero, card, stats)` chegam em `play` (`play.game`, `play.st`, `play.hero`, `play.me`, `play.card`) e em `stats`.
5. A lista de passos se traduz bloco a bloco:

| Python | Rust |
|---|---|
| `SelectStep(target_type=UNIT, output_key="victim_id", filters=[...])` | `SelectStep::unit(Key::VictimId, vec![...])` (também `::hex`, `::card`, `::number`, `::new`) |
| `RangeFilter(max_range=1)`, `TeamFilter(relation="ENEMY")`, `ObstacleFilter(is_obstacle=False)` | `Filter::within(1)`, `Filter::enemy()`, `Filter::empty()` |
| `is_mandatory=False` | `optional(passo)` |
| `active_if_key="x"`, `skip_if_key="x"` | `active_if(Key::X, passo)`, `skip_if(Key::X, passo)` |
| passo com campos que têm padrão: `MoveUnitStep(unit_id=hero.id, destination_key="victim_hex")` | o `struct` com os campos que o Python escreve e `..` para os padrões: `MoveUnit { unit: UnitRef::Id(me), destination_key: Key::VictimHex, ..Default::default() }` |
| passo com campos obrigatórios: `AttackSequenceStep(damage=d, range_val=1, target_id_key="victim_id")` | `AttackSequence { target_id_key: Some(Key::VictimId), ..AttackSequence::new(d, 1) }` |
| passo simples: `RecordHexStep(unit_key="victim_id", output_key="victim_hex")` | `Step::RecordHex { unit_key: Key::VictimId, output_key: Key::VictimHex }` |
| `CreateEffectStep(effect_type=..., scope=..., duration=...)` | `create_effect_step(play.card, ActiveEffect { ..ActiveEffect::new(tipo, escopo, duração) })` |
| `stats.primary_value`, `stats.range`, `stats.radius or 0` | `stats.primary_value`, `stats.range`, `stats.radius.unwrap_or(0)` |

6. Todo passo vira `Frame` com `.into()`. Dentro de `optional(..)`, `active_if(..)` e `skip_if(..)` nem isso precisa.
7. Cartas parecidas (níveis da mesma carta) dividem uma função no arquivo, como `charge` e `move_then_push` do Brogan.

Exemplo (Onslaught, do Brogan):

```rust
"onslaught" => vec![
    SelectStep::unit(Key::VictimId, vec![Filter::within(1), Filter::enemy()]).into(),
    Step::RecordHex { unit_key: Key::VictimId, output_key: Key::VictimHex }.into(),
    AttackSequence { target_id_key: Some(Key::VictimId), ..AttackSequence::new(damage, 1) }.into(),
    optional(MoveUnit {
        unit: UnitRef::Id(me),
        destination_key: Key::VictimHex,
        range: 1,
        ..Default::default()
    }),
],
```

Para conferir o herói: grave partidas dele (`tools/conferencia/trace_games.py`) e rode `cargo test --release --test trace -- --nocapture`. O relatório diz, por partida e por trecho, até onde foi e em que "não portado" parou.

### Como escrever um passo

- Uma variante em `steps::Step` com o nome da classe do Python sem o `Step`, e um comentário com o arquivo da referência.
- Poucos campos: variante com campos nomeados (`Step::PushUnit { .. }`). Muitos campos opcionais: um `struct` próprio com `Default` igual aos padrões do Python (`MoveUnit`) ou um `new(obrigatórios)` (`AttackSequence`, `SelectStep`), mais um `impl From<...> for Step`.
- Duas formas de chamar o mesmo passo do Python (id fixo ou chave) são uma variante só, com `UnitRef`/`HeroRef`/`CardRef`.
- Os campos de `GameStep` ficam em `engine::Base`: `pending` (`pending_input`), `optional` (`not is_mandatory`), `active_if` e `skip_if`.
- A função do passo recebe os campos, `base`, `game` e `st`, e devolve um `StepResult`:
  - `StepResult::done()`: terminou;
  - `StepResult::then(passos)`: terminou e empilha estes (o primeiro roda primeiro);
  - `StepResult::ask(Request::new(tipo, quem, opções))`: pede uma decisão. A resposta chega em `base.pending` e o passo roda de novo do começo;
  - `StepResult::abort()` e `StepResult::abort_if(obrigatório)`: aborta a ação;
  - `StepResult::event()`: terminou e houve evento público. O ensaio para no primeiro evento, então todo passo que emite `GameEvent` no Python tem de marcar.
- Uma linha no despacho (`Step::resolve`).

### Como escrever um filtro

- Uma variante em `filters::Filter` com o nome da classe do Python sem o `Filter`.
- Filtro que calcula algo uma vez por seleção (o `bind` do Python): um caso em `Filter::bind`, uma variante em `Bound` e o teste em `Bound::check`.
- Filtro sem preparo: só o caso em `apply` (o `bind` cai em `Bound::Apply`).
- Filtro com muitos campos opcionais segue o `RangeFilter`: `struct` com `Default`.

### Erros e `not_ported!`

- **Entrada de jogador** que o motor não consegue interpretar devolve `Err(InputError)`, com o estado igual: `submit_input` sem pedido em aberto, com resposta de tipo que o pedido não lê ou com id que não existe; `commit_card` e `pass_turn` fora do planejamento, repetidos ou com carta fora da mão.
- **Resposta do tipo certo fora das opções** continua aceita, como no Python: cada passo decide (em geral pede de novo). A checagem única existe e está desligada (`engine::REJECT_ANSWERS_OUTSIDE_THE_OFFER`), à espera do ticket `.scratch/motor-rust/issues/10-respostas-fora-da-oferta.md`.
- **Dados** (mapa, heróis, tabela de efeitos) devolvem `DataError`; a criação da partida, `SetupError`.
- **`not_ported!`** é um marcador de desenvolvimento, como o `todo!()`: o trecho da referência que o Rust ainda não tem. A conferência para ali, com o nome, em vez de seguir com um palpite. **Um herói só fica disponível para jogar quando a conferência dele está completa**: todas as partidas gravadas dele batem inteiras e nenhuma atinge um "não portado". Só então a linha dele em `HEROES` vira `true`, e `effects::hero_is_ready` passa a dizer sim. O servidor só oferece herói pronto, então nenhum caminho de herói disponível chega a um `not_ported!`.
- Tipo de efeito ativo que nenhuma carta portada cria (topologia, barreira, LOS_BLOCKER, PRE_ACTION_*, CONTROL_NEXT_ACTION...) para com "não portado" onde é consultado (`active::has_type`), em vez de ganhar campos que ninguém preenche.
- Os outros pânicos (`unreachable!`, `assert!`, `unwrap` de invariante) são defeito do motor, não entrada.

### Dados embutidos

`data/heroes.json`, `data/effects.json` e `data/maps/*.json` entram no binário (`include_str!`): `data::heroes()`, `Board::builtin("forgotten_island")` e a tabela de efeitos não leem disco, e o programa roda sozinho em outra máquina. Para atualizar, rode os exports de `tools/conferencia/` e recompile. Mapa ou heróis de outro lugar entram por `Board::from_json` e `data::heroes_from_json`.

A partida guarda, por carta, o que a tabela de efeitos diz dela (`Game::effect(carta)`): o jogo não procura efeito por texto.

### O ensaio

O ensaio (`src/probe.rs`) roda numa cópia do estado com `probe_depth + 1` (no Python a profundidade fica fora do estado).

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

| 07/12/2026 | Rust (`padroes-rust` `b486ffa`, release), depois da passada de padrões | 204,3 | 10.317 | 291.836 | antes e depois medidos alternados na mesma hora, 30 s cada, cpu 5 a 100%: base (`2e922b0`) 154,0 e 151,4 partidas/s; depois 204,3 e 184,8 (+22% a +33%). Em 16 rodadas de 3 s com a ordem sorteada, a passada mediana foi de 211,8 para 277,5 mil decisões/s (+31%) e a melhor de 240,7 para 310,4 mil |

A passada de padrões não tinha a velocidade como alvo. O ganho veio de quatro trocas de forma:
- chave do contexto de um byte no lugar de texto (cerca de +4% sozinha; o contexto como array indexado pela chave foi medido e ficou ~4% atrás do vetor pequeno);
- o efeito de cada carta resolvido na criação da partida, em vez de uma busca por texto num dicionário a cada consulta;
- a resposta do jogador (`Sel`) copiável;
- as ações secundárias e as listas da seleção emprestadas em vez de copiadas.

Lances idênticos: as respostas do `RandomAgent(seed)` da régua do Python são gravadas por `tools/regua/record_answers.py` (`tests/fixtures/regua/arien-brogan.jsonl.gz`), e o Rust as refaz. A preparação, fora do tempo medido, confere a cada decisão o tipo do pedido, o número de opções e se a resposta está entre elas. No fim confere vencedor, rodada e resumo final. As 20 batem.

Rodar (da raiz do repo):
```
PATH=$HOME/.cargo/bin:$PATH taskset -c 4-7,12-15 nice -n 19 cargo build --release --example regua
/usr/bin/time -v taskset -c 5 target/release/examples/regua --secs 30
taskset -c 5 target/release/examples/regua --diag
```

Diagnósticos do Rust (07/12, `--diag`, média por ponto de decisão; antes e depois da passada de padrões, medidos em sequência):

| | Antes (`2e922b0`) | Depois (`b486ffa`) |
|---|---|---|
| copiar o estado | 1,24 µs | 1,18 µs |
| listar as opções | 3,96 µs | 3,04 µs |
| aplicar uma decisão até a próxima | 4,82 µs | 3,72 µs |
| alocações por decisão | 37 blocos, 8,6 KB | 36 blocos, 6,5 KB |
| `State` no heap (média; máximo) | 4,4 KB; 8,1 KB | 4,2 KB; 6,6 KB |

Memória de pico: 6 MB. O `State` tem 488 bytes no lugar, em 34 blocos no heap.

Gargalos anotados (sem otimizar ainda):
- listar as opções toma ~59% do tempo;
- o ensaio clona o estado inteiro para cada opção ensaiada, e cada decisão aloca quase o mesmo que uma cópia do `State`;
- quem pede o ensaio monta um `Frame` copiando o próprio passo, e o ensaio copia esse `Frame` de novo (`SelectStep` de número, `ResolveCard`, `MayRepeat`);
- os filtros sem preparo são copiados para dentro do `Bound` a cada seleção (`Bound::Apply`);
- o `State` é 34 blocos no heap: vetores pequenos de tamanho fixo por partida (mão, descarte, lacaios, fichas) poderiam ficar no lugar;
- não há perfil, porque o `perf` precisa de sudo neste PC.

O autogroup do kernel divide a cpu entre sessões e ignora o `nice`, então a régua imprime também a taxa por tempo de cpu e a fatia de cpu que teve.

## Próximo

1. **O contrato com o frontend dentro do motor** (`docs/pesquisa/contrato-frontend.md`), antes dos heróis novos, para eles já nascerem certos:
   - os eventos de verdade (`GameEvent`: 38 tipos, 70 pontos de emissão), completos e na ordem, inclusive os de passos que abortaram; hoje o Rust só marca "houve evento";
   - o texto de cada pedido (o frontend reconhece pedidos pelo texto: "direction", "line of spaces") e o formato `to_dict` de cada tipo de pedido;
   - conferência de eventos e pedidos nas partidas gravadas.
2. **Servidor** com a mesma API REST e WebSocket do Python, para o frontend da main (contrato em `docs/pesquisa/contrato-frontend.md`). O jogo passa todo pelo WebSocket, com a visão inteira de cada jogador a cada mudança. Desfazer, rewind, log de replay e o resto do que é só do jogo ao vivo: liga/desliga por partida. Ele só oferece herói pronto (`effects::hero_is_ready`).
3. **Os outros 31 heróis** (30 jogáveis e a Cordelia; 566 efeitos), pelo plano de `docs/pesquisa/catalogo-dos-herois.md` e na forma de "Como escrever uma carta":
   - a fundação primeiro, em 3 etapas feitas pelo arquiteto: (1) passos utilitários, filtros genéricos e ganchos de carta; (2) fichas no tabuleiro, efeito de fim de turno, lacaios e zonas; (3) ação aninhada, cartas em jogadas/baralho, marcadores, deslocamento em dupla;
   - depois 13 lotes de heróis para devs em paralelo; a etapa 1 libera os lotes 1, 2 e 13, a etapa 2 os 3, 4 e 12, a etapa 3 os 5 a 11;
   - cada herói já tem 2 partidas gravadas contra o Brogan em `tests/fixtures/traces/<herói>-brogan.jsonl.gz` (a da Razzle fica em `traces-pendentes/` até existir herói de várias peças). `tools/conferencia/catalogar_herois.py --hero Nome` dá a ficha do que falta.
   - pendências: essas partidas ainda não têm eventos nem textos de pedido (regravar com `regravar_fixtures.py`), e o teste lê todas as partidas de uma vez (15 s e muita memória; passar a ler uma por vez).
4. Compilar para o Raspberry Pi 4 (aarch64 Linux) e para o Mac (aarch64 macOS).
