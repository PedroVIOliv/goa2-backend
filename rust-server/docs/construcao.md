# Construção do motor

Onde a construção está, o que já confere com o Python e o que vem depois. O porquê das decisões fica nos tickets do mapa (`.scratch/motor-rust/`).

## Como conferimos

Todo pedaço do Rust é comparado com o motor de referência (`ludoroo-ai`), sem confiar em leitura de código:

- **Fotos** (`tools/conferencia/`, rodados com o Python da referência; o comando está no topo de cada script):
  - `dump_board.py`: tabuleiros;
  - `py_values.py`: valores internos do CPython que o Rust imita;
  - `export_heroes.py`: dados dos heróis (`data/heroes.json`);
  - `trace_games.py`: partidas gravadas (com `--views`, também o CRC da visão de cada destinatário); `regravar_fixtures.py` regrava todas as fixtures (a lista delas está no script; heróis novos entram lá);
  - `dump_view.py`: a visão de cada destinatário numa decisão qualquer, para achar a diferença quando o teste aponta um CRC.
- **Partidas gravadas** (`tests/fixtures/traces/*.jsonl.gz`): a cada decisão, o resumo do estado, as opções oferecidas (em ordem canônica) e a escolha. O Rust refaz seguindo as mesmas escolhas e tem de chegar às mesmas ofertas e aos mesmos resumos. "X de M decisões" conta as que concordaram (resumo e ofertas); a que foi respondida antes de um "não portado" conta.
- **O contrato com o frontend** (desde 07/12): cada decisão gravada guarda também os `events` (os `GameEvent` emitidos desde a decisão anterior, completos e na ordem, antes do filtro por jogador) e, nas `input`, o `request` (o `to_dict()` que o frontend recebe). O fim da partida guarda os `end.events`. O teste compara, a cada decisão:
  - os eventos: a lista inteira, na ordem, campo a campo (`wire::event_json`);
  - o pedido: o JSON inteiro (`wire::request_json`), com o texto, os campos do tipo, os números de contexto e as opções **na ordem crua do Python**. As chaves do JSON podem vir em outra ordem; as listas, não.

  Para herói pronto (`effects::hero_is_ready`), qualquer diferença falha o teste. Para os outros, sai no relatório ("contrato igual em N comparações; M diferentes, a primeira: ...") sem falhar. Partida gravada sem `events` nem `request` (as dos heróis ainda não regravados) não tem o que comparar. Num trecho que começa de uma foto, a primeira comparação de eventos só exige o fim da lista: o Python gravou ali também o que veio antes da foto.
- **A visão por jogador** (desde 07/12, F1a): cada decisão gravada guarda `vh = [[CRC cru por destinatário], [CRC canônico por destinatário]]`, o CRC-32 da mensagem que cada um receberia (cada herói na ordem da mesa, depois o espectador): `view`, `input_request` filtrado, `awaiting_input` e `events` filtrados, com o relógio fixo. "Cru" é o JSON como vai no fio; "canônico" tem as chaves ordenadas. O teste monta as mesmas mensagens (`view::build_with`, `visibility::*`) e compara: o canônico diferente falha, o cru também (`RAW_VIEW_STRICT`). De vez em quando a decisão guarda a visão inteira (`vf`) para o teste mostrar a primeira diferença campo a campo; nas outras, `VIEW_DUMP=pasta` (e `VIEW_DUMP_AT=n`) escreve a do Rust e `dump_view.py` a do Python, para `diff`. Heróis ainda não prontos entram no relatório como o contrato. Partida gravada sem `vh` pula a visão. O tabuleiro e a visão de cada herói são serializados uma vez e o CRC deles combinado com `Crc::combine`, só refeitos quando mudam: sem isso o teste custava 4 vezes mais.
- **Pontos de retomada** (`points` em cada partida gravada; carregador em `src/engine/snapshot.rs`): fotos completas do estado, com a pilha de passos vazia, em dois momentos:
  - **começo de turno**: a primeira decisão de planejamento de cada turno (`round_start` no turno 1, `turn_start` nos outros; na rodada 1, a criação). Quem está sem carta já pode ter passado;
  - **fim do turno 4**: a entrada de `start_end_phase` no Python, quando o `FindNextActorStep` já saiu da pilha, os efeitos do turno já expiraram e o `EndPhaseStep` ainda não entrou. O Rust carrega a foto e chama o seu `phases::start_end_phase`.

  Cada ponto é refeito sozinho até o ponto seguinte (um trecho). Ao chegar a um começo de turno, o estado inteiro do Rust é comparado com a foto (o `Debug` do `State`). O que o `State` ainda não representa (efeito ativo, marcador, contexto não vazio...) vai na lista `unsupported` da foto (a ficha no tabuleiro saiu da lista em 07/12: a foto traz `token_state` e o `State` a carrega), e o ponto é pulado com aviso. A foto da criação carregada tem de dar o mesmo `State` de `create_game` (23 criações e as partidas).
- **Cobertura: o que as partidas exercitam** (desde 07/12). Bater inteiro não quer dizer que todo efeito de carta rodou: as partidas de `regravar_fixtures.py` são 2 por herói, 1 contra 1, de um jogador aleatório. Três ferramentas fecham o furo:
  - `trace_games.py` grava em cada partida o campo `coverage` (o Rust não o lê). A medição é de `medir_cobertura.py`, por fora (monkeypatch): a referência não é editada e as decisões, os eventos e os pontos saem idênticos aos de antes. Conta, por efeito de carta (o id): quantas vezes rodou cada gancho (`build_steps`, defesa, bloqueio, passiva, `should_offer_passive`, proibição de ação, auras), cada classe de passo e de filtro das listas dele (com o prompt, para duas seleções da mesma carta contarem à parte: `SelectStep[Select adjacent unit to attack]`) e, à parte, o que só rodou no ensaio do menu. Os passos que um passo do efeito cria na hora herdam a origem dele. Mais a contagem da partida inteira por classe de passo e de filtro, e o nível final de cada herói.
  - `python3 tools/conferencia/cobertura.py <Herói>` mostra, por carta, o que rodou e quantas vezes, e lista o que **nunca rodou** (ou só no ensaio). O padrão são as partidas em que todos os heróis estão prontos, as que o Rust refaz inteiras. A unidade é o gancho, o passo e o filtro de cada carta, não o ramo de dentro de um passo (um `CheckDistance` que só deu "sim" conta como rodou).
  - `python3 tools/conferencia/gravar_cobertura.py <Herói>` grava `tests/fixtures/traces/<herói>-cobertura.jsonl.gz`: gera algumas centenas de partidas candidatas (1 contra 1, 2 contra 1, 1 contra 2 e 2 contra 2, o herói em cada lugar, só heróis prontos de companhia, rápidas e longas, quatro estilos de jogador: o aleatório, o que prefere a ação principal da carta, e dois que também vão para perto do inimigo ou do aliado), mede cada uma e escolhe, de forma gulosa com busca local, as até 6 partidas (até ~1 MB) que cobrem mais itens. No fim lista o que nenhuma candidata cobriu. As fixtures de cobertura entram na conferência como as outras (`TRACE=<herói>-cobertura`).
- O teste lê uma partida por fio e refaz até 8 ao mesmo tempo: com a visão, 15 s e ~930 MB de pico (cada partida em andamento ocupa ~130 MB); `TRACE_JOBS=1` volta a uma por vez (143 MB, 1 min 25 s de cpu). Antes da visão e do paralelo eram 13 s e 143 MB com as 35 de cobertura (sem elas, 10 s; eram 15 s e ~2 GB com todas na memória). `cargo test --release` inteiro: 24 s antes da visão; 33 a 35 s com a visão e o teste de vazamento (máquina com a geração do bot). Partida de heróis prontos que para num "não portado" é falha (antes só saía no relatório).
- Para caçar divergência em escala: `gravar_cobertura.py <Herói> --dry-run --salvar-todas <pasta>` guarda todas as candidatas, e `TRACE_DIR=<pasta> cargo test --release --test trace` as refaz no Rust (uma por vez na memória).
- **Com o frontend de verdade** (teste de fumaça, 07/12): o frontend `master` joga contra o servidor Rust. Receita:
  1. `cargo build --release -p goa2-server` e, numa pasta temporária (ele grava ali), `GOA2_HOST=127.0.0.1 GOA2_PORT=8028 <repo>/target/release/goa2-server`.
  2. Um clone do `goa2-frontend` na `master`, numa pasta temporária: `npm ci`, os modelos 3D de verdade (`git lfs pull`, ou copiar do checkout principal os arquivos que o clone trouxe como ponteiro do LFS: sem eles os modelos não carregam) e `.dev.vars` com `BACKEND_ORIGIN=http://localhost:8028`. Depois `npx vite --port 3028 --strictPort --host 127.0.0.1`.
  3. `http://127.0.0.1:3028/create`, "Manual setup", criar a partida e abrir o link de cada jogador num contexto de navegador separado (cada link tem o seu token).
  4. Jogar um turno pelos dois lados: escolher e confirmar carta, escolher ação, escolher casa no tabuleiro, confirmar; o jogo passa sozinho para o turno seguinte.

  Resultado de 07/12 (Arien × Brogan): lista de heróis, criação, planejamento, resolução, movimento e passagem de turno funcionam, nenhum erro vindo do servidor. O único aviso do console é do próprio frontend: a carta virada do adversário vem sem `id` (igual no Python, `views.py`) e o `CommittedCards` usa `key={card.id}`, então o React avisa de chave repetida no modo de desenvolvimento. Faltam o desfazer (F4), o rewind (F5) e o relógio (F6).
- `cargo test --release` roda tudo, sempre nas cpus livres: `taskset -c 4-7,12-15 nice -n 19`. Antes de cada commit também: `cargo fmt` e `cargo clippy --all-targets -- -D warnings` sem avisos (exceção a um lint só com `#[allow]` local e o porquê num comentário).

## Feito e conferido

| Peça | Arquivo | Conferência |
|---|---|---|
| Tabuleiro: casas numeradas, vizinhas, zonas, nascimentos, faixas | `src/domain/board.rs` | os 6 mapas, casa a casa |
| Ordem de `set` do CPython e `random.Random` (moeda, minas) | `src/py.rs` | valores do CPython 3.14 |
| Dados dos heróis, embutidos no binário | `src/data.rs` | lidos do JSON exportado |
| O que cada efeito implementa (ganchos, passivas, auras) | `src/effects/mod.rs`, `data/effects.json` | exportado do Python |
| Estado e criação da partida | `src/domain/state.rs` | 23 criações: 1v1 a 5v5, 5 mapas, 2 faixas |
| Pilha de passos, contexto, pedidos, aborto | `src/engine/mod.rs`, `src/engine/context.rs` | partidas gravadas |
| Entrada de jogador inválida como `Err`, sem mudar o estado; herói pronto para jogar | `src/error.rs`, `src/engine/mod.rs`, `src/engine/phases.rs` | `tests/input.rs` |
| Planejamento, revelação, iniciativa, desempate, fim do turno | `src/engine/phases.rs`, `src/engine/steps/phases.rs`, `src/engine/steps/selection.rs` | partidas gravadas |
| Menu de ação (`ResolveCardStep`) com o ensaio | `src/engine/steps/cards.rs`, `src/engine/probe.rs` | partidas gravadas |
| Movimento e viagem rápida: casas alcançáveis, filtros de casa, seleção de casa | `src/engine/rules.rs`, `src/engine/filters/mod.rs`, `src/engine/steps/mod.rs` | partidas gravadas |
| Pontos de retomada: `State` a partir da foto do Python | `src/engine/snapshot.rs` | foto da criação = `create_game`; resumo de cada foto |
| Fim da rodada: batalha de lacaios com escolha do time, empurrão de onda (uma faixa) com deslocamento dos que não nascem, cartas voltando, subir de nível, moeda de consolo, upgrades | `src/engine/end_phase.rs` | 129 trechos "fim do turno 4 → turno seguinte" com o `State` inteiro igual, 2 deles até o fim da partida |
| Renascimento (`RespawnHeroStep`) | `src/engine/end_phase.rs` | ofertas de `CHOOSE_RESPAWN` e `CHOOSE_RESPAWN_HEX` (1 caso) |
| Contrato com o frontend: eventos como dado, pedido completo (texto, campos do tipo, contexto) e opções na ordem do Python | `src/domain/wire.rs` e os passos | eventos e pedidos das partidas gravadas, a cada decisão |
| Visão por jogador, filtro de eventos e de pedidos | `src/domain/view.rs`, `src/domain/visibility.rs` | CRC cru e canônico de cada destinatário, a cada decisão, em todas as partidas dos heróis prontos (inclusive 2 de 2 contra 2); `tests/leak.rs`; a sonda do servidor sem `--sem-visao` |
| Desfazer: foto e âncora, `can_rollback`, `ROLLBACK`, congelar | `src/engine/session.rs`, `src/engine/mod.rs` | `tests/rollback.rs` (a foto não muda o jogo; voltar e responder de novo dá o mesmo fim), `server/tests/live.rs`, e a sonda do servidor com `--rollback-a-cada` contra a gravação do Python, sem `--sem-desfazer` |

Também conferidos pelas partidas gravadas: combate (ataque, reação com carta de defesa, modificador dos lacaios, imunidade do lacaio pesado, derrota com moedas e vidas, fim de jogo), efeitos ativos (`src/engine/active.rs`), as 36 cartas de Arien e Brogan e as 18 da Rowenna (`src/effects/`, com os passos em `src/engine/steps/`), a passiva da Living Tsunami e a volta do lacaio à zona.

**Até onde a conferência chega (07/12):** Arien × Brogan está completo. As 18 partidas gravadas batem inteiras, decisão a decisão, até o fim: 13 longas (sementes 1-13) e 5 rápidas com os lados trocados. São 4.236 trechos, todos chegam ao ponto seguinte com o estado igual, nenhum pulado, e nenhum "não portado" é atingido. O contrato também: 41.202 comparações iguais no replay desde o começo (os eventos nos 24.000 pontos, 18 deles o fim da partida, e 17.202 pedidos), e de novo em cada trecho.

**Rowenna e Misa (07/12):** os dois primeiros heróis portados sobre a fundação estão prontos (`effects::hero_is_ready`). As 2 partidas de cada uma contra o Brogan batem inteiras: Rowenna com 2.802 decisões, 490 trechos e 4.822 comparações de contrato; Misa com 2.094 decisões, 365 trechos e 3.606 comparações. O que as partidas exercitam de cada herói pronto, antes e depois das fixtures de cobertura, e o que ficou sem rodar, está na tabela do "Roteiro do dev".

**Partidas aleatórias** (`tests/random_games.rs`, desde 07/12): os heróis prontos jogam entre si até o fim, 1 contra 1 e 2 contra 1, com escolhas sorteadas. É uma checagem de estabilidade (nenhum `not_ported!`, nenhum outro pânico, toda partida acaba), não de regra: 480 partidas e 577 mil decisões em 3 s a cada `cargo test`.

Do contrato, as fixtures de cobertura (partidas de 2 contra 1 e 2 contra 2) passaram a exercitar o pedido de desempate entre heróis do mesmo time (`CHOOSE_ACTOR`, 58 pedidos), o descarte forçado (`ForceDiscard`, `ForceDiscardOrDefeat`) e as moedas por efeito e por assistência. Seguem sem partida gravada: a proteção de lacaio (pedido e `MINION_PROTECTED`), os eventos de ficha (`TOKEN_MOVED`, `TOKEN_PUSHED`) e o menu com valor "-" (não revisto em 07/12).

Os efeitos que antes só passavam pelo ensaio do menu (`dangerous_current`, `war_drummer`, `master_skald`, `rogue_wave`) rodam agora nas fixtures de cobertura do Arien e do Brogan. A escolha atrás do alvo no `dangerous_current` é ramo de dentro de um passo, que a cobertura não mede.

## Como o código está organizado

O Python é o juiz das regras; a forma é Rust (regra fundamental do `CLAUDE.md`). Quem porta um herói copia a forma de `src/effects/arien.rs` e `src/effects/brogan.rs`.

### Onde fica cada coisa

`src/` espelha as pastas do Python (`src/goa2/`): `domain/` (os dados da partida, o que o frontend recebe e vê), `engine/` (as regras e o laço) e `engine/steps/` (os passos). Os heróis ficam em `effects/` (os `scripts/*_effects.py`). Na raiz ficam `lib.rs`, `error.rs`, `py.rs` e `data.rs`.

| Arquivo | O que tem |
|---|---|
| `src/domain/board.rs`, `src/data.rs` | Mapas e heróis, embutidos no binário |
| `src/domain/state.rs` | O estado da partida (`State`), os dados fixos (`Game`) e a criação (`create_game`) |
| `src/domain/wire.rs` | O que o frontend recebe: os eventos (`GameEvent`, `EventType`, `Events`), o texto dos pedidos (`Prompt`, `V`) e os JSON iguais aos do Python (`event_json`, `request_json`, `card_json`) (o `domain/events.py` e o `domain/input.py`) |
| `src/domain/view.rs`, `src/domain/visibility.rs`, `src/engine/starting_positions.rs` | A visão por jogador (`view::build`, igual à do Python, o `domain/views.py`), o filtro de pedidos e eventos (no Python, `server/visibility.py`) e as posições iniciais que a visão lê. O treino não usa nenhum dos três |
| `src/engine/context.rs` | O contexto de execução: as chaves (`Key`), os valores (`Val`) e o `Ctx` |
| `src/engine/mod.rs` | A pilha de passos (`Frame`, `Base`, `StepResult`, `process_stack`), os pedidos (`Request`, `ReqKind`, `Sel`, `Choice`), a porta de entrada (`submit_input`), `UnitRef`/`HeroRef`/`CardRef` e o `not_ported!` |
| `src/engine/steps/mod.rs` | O enum `Step` com o despacho (`Step::resolve`) |
| `src/engine/steps/<assunto>.rs` | As funções dos passos, um arquivo por arquivo de `engine/steps/` do Python: `selection.rs` (`SelectStep`, `MultiSelect`, o desempate), `movement.rs` (`MoveSequence`, `MoveUnit`, empurrar, trocar), `utility.rs` (contar, repetir, percorrer, checagens de contexto), `cards.rs` (o menu de ação e o ciclo da ação, descarte forçado, moedas, contar cartas, limpar), `passives.rs` (o `steps/effects.py`: o nome `effects` já é das cartas), `phases.rs` (o turno do herói e o fim dele), `markers.rs` (fichas e marcadores). Passo novo vai para o arquivo do assunto dele; se o assunto ainda não tem arquivo (`pieces.rs`, `spells.rs`...), crie |
| `src/engine/combat.rs`, `src/engine/end_phase.rs`, `src/engine/phases.rs` | Ataque e defesa (o `steps/combat.py` e o `steps/reactions.py`); fim da rodada e renascimento; planejamento e ordem dos turnos |
| `src/engine/active.rs` | Efeitos ativos |
| `src/engine/filters/mod.rs` | Os filtros de candidatos: a variante `Filter`, o preparo (`bind`) e o teste por candidato (`Bound::check`), o `filters_base.py` |
| `src/engine/filters/<arquivo do Python>.rs` | O `apply` dos filtros sem preparo, um arquivo por `filters_*.py`: `hex.rs`, `units.rs`, `geometry.rs`, `cards.rs`, `composite.rs`. Filtro novo: a variante em `mod.rs` e o braço no `apply` do arquivo do assunto dele |
| `src/engine/rules.rs`, `src/engine/probe.rs` | Regras soltas (valores, movimento, proibições); o ensaio |
| `src/effects/mod.rs` | A tabela de efeitos, o trait `HeroEffects`, a lista `HEROES`, o prelúdio e os atalhos das cartas |
| `src/effects/<herói>.rs` | As cartas de um herói |
| `src/error.rs` | `InputError`, `DataError`, `SetupError` |
| `src/engine/snapshot.rs`, `src/py.rs` | Ferramentas da conferência (fotos do Python) e as imitações do CPython |
| `src/engine/replay.rs` | Refazer uma partida de um log de decisões: `Setup` (o cabeçalho), `build`, `apply` (um registro), `restore` (o log todo), `rewind` (até a posição `to`, resolvendo os `ov_rewind`). Sem rede e sem disco; o servidor lê o arquivo (`server/src/store.rs`) e chama aqui |
| `src/engine/session.rs` | O jogo ao vivo, sem rede: a sessão (jogada de jogador, resultado, `request_id`, textos de erro do Python) e o desfazer (a foto, a âncora, `rollback`, congelar). O treino não a usa |
| `server/` | O servidor REST e WebSocket (pacote `goa2-server`, membro do workspace; tokio e axum só existem aqui). Desenho em `docs/pesquisa/servidor-rust.md`; sonda e comparador em `tools/servidor/` |

### Tipos em vez de texto

- **Chave do contexto:** `Key` (enum de um byte). Chave nova, do motor ou de uma carta, é uma linha em `keys!` (`src/engine/context.rs`) com o nome do Python ao lado: `PushTargetId = "push_target_id",`. `Key::as_str()` devolve o nome do Python, para mensagens.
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
| `SelectStep(target_type=UNIT, prompt="Select adjacent unit to attack", output_key="victim_id", filters=[...])` | `SelectStep::unit("Select adjacent unit to attack", Key::VictimId, vec![...])` (também `::hex`, `::card`, `::new`). O texto é copiado letra a letra |
| `SelectStep(target_type=NUMBER, prompt="Choose attack mode", number_options=[1, 2], number_labels={1: "Attack Adjacent", 2: "..."})` | `SelectStep::number("Choose attack mode", Key::AttackChoice, &[(1, "Attack Adjacent"), (2, "...")])` |
| `MayRepeatOnceStep(steps_template=[...], prompt="...")` | `MayRepeat { prompt: "...", ..MayRepeat::once(passos) }` (sem `prompt`, o padrão do Python) |
| `RangeFilter(max_range=1)`, `TeamFilter(relation="ENEMY")`, `ObstacleFilter(is_obstacle=False)` | `Filter::within(1)`, `Filter::enemy()`, `Filter::empty()` |
| `is_mandatory=False` | `optional(passo)` |
| `active_if_key="x"`, `skip_if_key="x"` | `active_if(Key::X, passo)`, `skip_if(Key::X, passo)` |
| passo com campos que têm padrão: `MoveUnitStep(unit_id=hero.id, destination_key="victim_hex")` | o `struct` com os campos que o Python escreve e `..` para os padrões: `MoveUnit { unit: UnitRef::Id(me), destination_key: Key::VictimHex, ..Default::default() }` |
| passo com campos obrigatórios: `AttackSequenceStep(damage=d, range_val=1, target_id_key="victim_id")` | `AttackSequence { target_id_key: Some(Key::VictimId), ..AttackSequence::new(d, 1) }` |
| passo simples: `RecordHexStep(unit_key="victim_id", output_key="victim_hex")` | `Step::RecordHex { unit: UnitRef::Key(Key::VictimId), output_key: Key::VictimHex }` |
| `CreateEffectStep(effect_type=..., scope=..., duration=...)` | `create_effect_step(play.card, ActiveEffect { ..ActiveEffect::new(tipo, escopo, duração) })` |
| `stats.primary_value`, `stats.range`, `stats.radius or 0` | `stats.primary_value`, `stats.range`, `stats.radius.unwrap_or(0)` |

6. Todo passo vira `Frame` com `.into()`. Dentro de `optional(..)`, `active_if(..)` e `skip_if(..)` nem isso precisa.
7. Cartas parecidas (níveis da mesma carta) dividem uma função no arquivo, como `charge` e `move_then_push` do Brogan.

Exemplo (Onslaught, do Brogan):

```rust
"onslaught" => vec![
    SelectStep::unit(
        "Select adjacent unit to attack",
        Key::VictimId,
        vec![Filter::within(1), Filter::enemy()],
    )
    .into(),
    Step::RecordHex { unit: UnitRef::Key(Key::VictimId), output_key: Key::VictimHex }.into(),
    AttackSequence { target_id_key: Some(Key::VictimId), ..AttackSequence::new(damage, 1) }.into(),
    optional(MoveUnit {
        unit: UnitRef::Id(me),
        destination_key: Key::VictimHex,
        range: 1,
        ..Default::default()
    }),
],
```

Para conferir o herói, siga o roteiro abaixo.

### Roteiro do dev: portar um herói

O exemplo é a Rowenna (`src/effects/rowenna.rs`), o primeiro herói portado sobre a fundação; a Misa (`src/effects/misa.rs`) é o segundo, com efeito ativo e mecânica própria. Os comandos rodam da raiz do repo, com `PATH=$HOME/.cargo/bin:$PATH` e, no PC de trabalho, `taskset -c 4-7,12-15 nice -n 19` na frente.

1. **A ficha.** `python3 tools/conferencia/catalogar_herois.py --ref /var/www/html/goa2/goa2-backend.wt/ludoroo-ai --hero Rowenna` lista, por carta, os passos e filtros que ela usa e quais o Rust ainda não tem. Leia também o `goa2/scripts/<herói>_effects.py` inteiro: a ficha lê nomes, não argumentos.
2. **O que falta no motor.** Peça que só o seu herói usa: escreva-a (ver "Como escrever um passo" e "Como escrever um filtro"). Peça que outro herói também usa e não está na lista da etapa (abaixo): avise antes de escrever, para não nascerem duas. Argumento que um passo existente ainda não aceita: acrescente o campo, com o padrão do Python.
3. **O arquivo do herói.** `src/effects/<herói>.rs`, na forma de "Como escrever uma carta"; uma linha em `HEROES` com `false`; as chaves de contexto novas em `keys!` (`src/engine/context.rs`), num bloco com o nome do herói. Traduza bloco a bloco, com os textos copiados letra a letra. Carta que herda de outra no Python (`class FairShareEffect(TokenOfGratitudeEffect)`) divide o braço do `match`: `"token_of_gratitude" | "fair_share" => ...`. Níveis da mesma carta dividem uma função.
4. **A conferência.** `TRACE=rowenna cargo test --release --test trace -- --nocapture` roda só as 2 partidas do herói (meio segundo). Cada partida diz até onde foi: "N de M decisões; não portado: ..." é o próximo efeito a escrever; "decisão K: pedido diferente" ou "estado diferente" mostra o que o Rust deu e o que o Python gravou. Corrija e rode de novo, até as duas darem "fim da partida", todos os trechos "chegaram ao ponto seguinte" e o contrato vir sem "diferentes".
5. **Cobertura.** Bater as 2 partidas `<herói>-brogan` não quer dizer que todo efeito rodou: são 1 contra 1, de um jogador aleatório, que joga muita ação secundária. Rode `python3 tools/conferencia/gravar_cobertura.py <Herói>` (uns 3 minutos, 8 processos; só Python): ele gera 576 partidas candidatas (de 1 contra 1 a 2 contra 2, com os heróis prontos de companhia e 4 estilos de jogador), mede o que cada uma executou e grava `tests/fixtures/traces/<herói>-cobertura.jsonl.gz` com as até 6 partidas (até ~1 MB) que cobrem mais. No fim ele lista o que nenhuma candidata cobriu, e o que alguma cobriu e o teto cortou. `python3 tools/conferencia/cobertura.py <Herói>` mostra, por carta, quantas vezes cada gancho, passo e filtro rodou nas fixtures do repo (`--faltas` só o que falta, `--fixture <arquivo>` uma fixture). Depois confira: `TRACE=<herói>-cobertura cargo test --release --test trace -- --nocapture`. Aqui aparecem as divergências que as 2 partidas não pegam (na Brynn, o texto do pedido de repetir o ataque, sem o " (0/1 done)"): cada uma o Python decide; corrija o Rust até as partidas baterem inteiras.
6. **Pronto.** Cada efeito do herói rodou numa partida gravada que o Rust refaz inteira, ou está na lista "Não coberto" abaixo com o motivo; a fixture `<herói>-cobertura` é commitada. Aí a linha em `HEROES` vira `true` e o herói entra em `only_checked_heroes_are_ready` (`tests/input.rs`). A partir daí o contrato dele é comparado em modo estrito, e uma partida de heróis prontos que para num "não portado" falha o teste. As partidas aleatórias (`HEROES=<herói>,Rowenna,Brogan SEEDS=600 PROMPTS=1 cargo test --release --test random_games -- --nocapture`) seguem valendo como checagem de estabilidade (nenhum `not_ported!`, nenhum pânico), não de regra. Para caçar divergência em escala, `gravar_cobertura.py <Herói> --dry-run --seed-base <outra> --salvar-todas <pasta>` e `TRACE_DIR=<pasta> TRACE=<herói> cargo test --release --test trace`: refaz as 576 candidatas, uma por vez na memória (de 1,5 a 3 min e 150 MB por herói).
7. **O commit.** `cargo fmt`, `cargo clippy --all-targets -- -D warnings` e `cargo test --release` verdes; a régua antes e depois se você mexeu no motor (não nas cartas). No relatório, diga o que a fixture de cobertura exercita (a tabela abaixo ganha uma linha) e o que ficou em "Não coberto", com o motivo.

Cobertura dos heróis prontos (07/12). "Efeitos completos" são os efeitos de carta (`effect_id`) em que todo gancho, passo e filtro das listas dele rodou ao menos uma vez fora do ensaio do menu; "itens" são esses ganchos, passos e filtros, mais o item `ult ativa` (algum efeito do herói rodou com ele no nível 8 ou mais). "Antes" é o que as partidas `<herói>-brogan` (e as de Arien × Brogan) executam; "agora" é só a fixture de cobertura. O universo é o mesmo nas duas colunas.

| Herói | Efeitos | Completos antes | Completos agora | Itens antes | Itens agora | Fixture de cobertura |
|---|---|---|---|---|---|---|
| Arien | 18 | 14 | 18 | 96 de 112 | 112 de 112 | 4 partidas, 192 KB |
| Brogan | 18 | 13 | 18 | 111 de 130 | 130 de 130 | 3 partidas, 134 KB |
| Rowenna | 18 | 2 | 17 | 50 de 169 | 168 de 169 | 5 partidas, 309 KB |
| Misa | 18 | 5 | 18 | 63 de 136 | 136 de 136 | 5 partidas, 285 KB |
| Brynn | 17 | 2 | 16 | 108 de 203 | 202 de 203 | 6 partidas, 368 KB |
| Sabina | 18 | 5 | 18 | 63 de 139 | 139 de 139 | 6 partidas, 295 KB |
| Wasp | 18 | 7 | 18 | 58 de 128 | 128 de 128 | 6 partidas, 268 KB |
| Wuk | 18 | 6 | 18 | 93 de 171 | 171 de 171 | 6 partidas, 360 KB |
| Xargatha | 18 | 5 | 18 | 55 de 102 | 102 de 102 | 6 partidas, 259 KB |
| Garrus | 18 | 8 | 18 | 70 de 162 | 162 de 162 | 5 partidas, 250 KB |
| Ignatia | 17 | 3 | 15 | 75 de 195 | 192 de 195 | 6 partidas, 487 KB |
| Mortimer | 18 | 6 | 18 | 111 de 285 | 285 de 285 | 6 partidas, 463 KB |
| Whisper | 18 | 5 | 18 | 41 de 148 | 148 de 148 | 6 partidas, 330 KB |
| Swift | 18 | 10 | 18 | 93 de 142 | 142 de 142 | 3 partidas, 177 KB |
| Cutter | 18 | 6 | 18 | 100 de 203 | 203 de 203 | 3 partidas, 187 KB |
| Silverarrow | 18 | 11 | 18 | 59 de 111 | 111 de 111 | 4 partidas, 281 KB |
| Takahide | 20 | 6 | 20 | 21 de 172 | 172 de 172 | 5 partidas, 701 KB |
| Tigerclaw | 18 | 4 | 17 | 60 de 143 | 136 de 143 | 5 partidas, 644 KB |
| Bain | 18 | 4 | 18 | 34 de 116 | 116 de 116 | 6 partidas, 711 KB |
| Dodger | 18 | 5 | 17 | 41 de 85 | 84 de 85 | 6 partidas, 670 KB |
| Widget | 18 | 6 | 18 | 69 de 178 | 178 de 178 | 3 partidas, 530 KB |
| Mrak | 17 | 9 | 17 | 103 de 173 | 173 de 173 | 3 partidas, 594 KB |
| Trinkets | 18 | 7 | 18 | 81 de 121 | 121 de 121 | 3 partidas, 229 KB |
| Ursafar | 18 | 7 | 18 | 52 de 122 | 122 de 122 | 6 partidas, 313 KB |

As 35 partidas de cobertura batem inteiras no Rust (35.964 comparações de contrato, nenhuma diferença). Uma divergência apareceu ao refazer as fixtures: na Brynn, o pedido de repetir o ataque da `split_attack` saía sem o " ({}/{} done)" que o `MayRepeatOnceStep` acrescenta (corrigido em `src/effects/brynn.rs`; as 2 partidas da Brynn contra o Brogan não chegavam lá). Depois disso, a caça em escala (576 candidatas por herói, com outras sementes que as das fixtures, refeitas no Rust) não achou mais nenhuma, nos sete. Rowenna e Misa também foram refeitas em 4 outros mapas (192 candidatas por mapa, as duas juntas): `narrow_passages` e `vexing_cliffs_v2` batem; `magma_and_ice` e `across_the_river` têm duas faixas e todas as partidas que param, param no `CheckLanePushStep` de várias faixas, ainda não portado (por isso as fixtures usam o `forgotten_island`). O Arien e o Brogan já estavam quase completos nas partidas antigas (18 partidas entre eles); o ganho grande é dos que só tinham as 2 contra o Brogan.

**Lotes 3 e 4 (07/12):** as fixtures de cobertura do Wuk, da Xargatha e da Garrus, que ficaram sem na primeira leva, foram gravadas e batem inteiras (Wuk 6 partidas, Xargatha 6, Garrus 5; 18 de 18 efeitos completos nos três, de 6, 5 e 8 antes). Uma divergência apareceu, no Wuk: o efeito de `claim_dominance` e `assert_dominance` tinha o alcance `SelfOnly`, e o Python grava `AllUnits` (a foto do ponto de retomada acusou; corrigido em `src/effects/wuk.rs`). Mortimer (6 partidas, 463 KB), Ignatia (6 partidas, 487 KB) e Whisper (6 partidas, 330 KB) também batem inteiros: as 2 partidas contra o Brogan, as fixtures de cobertura e 7.200 partidas aleatórias cada um (12 mesas com a Rowenna e o Brogan, 600 sementes) sem parada. A Whisper cobre o `ForceDefenseCardMovementStep` numa partida gravada (Brogan × Whisper): desligar o passo de propósito faz a conferência acusar. Em escala (`gravar_cobertura.py <Herói> --dry-run --seed-base 900 --salvar-todas` e `TRACE_DIR`): 576 candidatas de cada herói dos lotes 3 e 4 e dos três da cobertura, outras sementes que as das fixtures, todas batem inteiras (Wuk 1.323.117 comparações de contrato, Xargatha 1.078.010, Garrus 1.150.119 em 572 de 576, Mortimer 1.398.776, Ignatia 983.297, Whisper 1.080.966). As 4 candidatas da Garrus que faltam são uma mesma partida de 118 rodadas em que o Mortimer passa de 255 de ouro: `HeroState::gold` é `u8` (no Python é inteiro sem teto), a conta agora satura em vez de dar a volta, mas o resumo do estado ainda difere (255 contra 256). Só o resumo: o ouro de herói no nível 8 não muda regra nenhuma. Corrigir de vez é trocar o tipo para `u16` e o `as u8` do `snapshot.rs` (arquivo de outro dev), por isso ficou como pendência. A caça também achou a ordem dos itens no resumo do estado (o Python ordena pelo nome do atributo, não pela ordem do enum), só do resumo. Foi esta caça que achou o `_clear_to_pending_combat` que faltava (abaixo). Limite: a maioria dos trechos do Mortimer (Zombie, árvore) e parte dos da Ignatia (Magma) pulam a foto do ponto de retomada por "ficha no tabuleiro", porque o gravador (`trace_games.py`) ainda não grava `token_state`; as decisões e o contrato batem inteiros mesmo assim.

**Lote 5 (08/12):** Swift, Cutter e Silverarrow estão prontos. As 2 partidas de cada um contra o Brogan batem inteiras (Swift 1.091 e 1.305 decisões, 4.146 comparações de contrato; Cutter 1.035 e 1.259, 3.967; Silverarrow 1.444 e 1.784, 5.610) e as fixtures de cobertura também (Swift 3 partidas, 7.642 comparações no total das 5; Cutter 3 partidas, 7.752; Silverarrow 4 partidas, 10.787), todas na primeira rodada de conferência, sem divergência de regra. As `<herói>-brogan` dos três foram regravadas (`regravar_fixtures.py --only ...`) para trazer o campo `coverage`. Em escala (`gravar_cobertura.py <Herói> --dry-run --seed-base 900 --salvar-todas` e `TRACE_DIR`): 576 candidatas de cada um batem inteiras (Swift 971.026 comparações de contrato, Cutter 1.030.979, Silverarrow 1.029.037); 15 das 576 da Cutter terminam com a vitória solo da A Fistful of Coins, e o fim bate (o vencedor é o id do herói). A fixture `cutter-cobertura` (semente 303) também termina assim. As partidas aleatórias (`HEROES=<herói>,Rowenna,Brogan SEEDS=600`, 12 mesas, 7.200 partidas cada) não param: Swift 8,4 milhões de decisões, Cutter 9,1 milhões, Silverarrow 8,5 milhões. Mutação (a peça nova quebrada de propósito, o herói refeito): `MOVEMENT_AURA_ZONE`, `AdjacentToTerrain`, `ClearLineOfSight`, `SameDirectionFromOrigin`, `MoveTowardTarget`, `CheckZoneChange` e `ComputeDistance` são acusados pelas fixtures commitadas; o pagamento do `MINION_DEFEAT_BOUNTY` e a fronteira das 13 moedas não (abaixo, em "Não coberto"). Alguns trechos pulam a foto por contexto que sobra de um gatilho de fim de turno (`delayed_jump_dest` da Swift, também na Cutter com a Swift de companhia; `sentinel_victim` e as chaves do descarte forçado na Silverarrow): as decisões e o contrato desses trechos batem no replay desde o começo. O único ajuste que a conferência pediu foi do gravador: o campo `grants_pass_through_obstacles` do `MOVEMENT_AURA_ZONE` passou a constar em `EFFECT_FIELDS` (`trace_games.py`) e no `snapshot.rs`; antes o ponto era pulado.

**Lote 6 (08/12):** Takahide, Tigerclaw e Bain estão prontos, e o F6 (cartas) fechou por inteiro. As 2 partidas de cada um contra o Brogan batem inteiras, com as visões por jogador (CRC) a cada decisão (Takahide 963 e 1.222 decisões, 3.764 comparações de contrato; Tigerclaw 2.170 e 1.592, 6.494; Bain 1.501 e 920, 4.162), e as fixtures de cobertura também (Takahide 5 partidas, 5.191 comparações; Tigerclaw 5 partidas, 5.168; Bain 6 partidas, 5.227), todas na primeira rodada de conferência, sem divergência de regra do Python. As `<herói>-brogan` dos três foram regravadas para trazer o campo `coverage`. Em escala (`gravar_cobertura.py <Herói> --dry-run --seed-base 900 --salvar-todas` e `TRACE_DIR`): 576 candidatas de cada um batem inteiras (Takahide 1.075.587 comparações de contrato, Tigerclaw 1.055.454, Bain 1.112.791). Partidas aleatórias (`HEROES=<herói>,Rowenna,Brogan SEEDS=600`, 12 mesas, 7.200 partidas cada) não param: Takahide 9,3 milhões de decisões, Tigerclaw 9,6, Bain 9,2; uma mesa com os três e a Swift (21.600 partidas, 30,0 milhões de decisões) também não. Mutação (a peça quebrada de propósito, o herói refeito): a marca de fronteira do desfazer na revelação do palpite do Bain (`RollbackReanchorPending`), a passiva `a_complicated_profession` do Bain e o raio do roubo da Tigerclaw são acusados pelas fixtures commitadas. O único item sem partida é a repetição da `cloak_and_daggers` (abaixo, em "Não coberto"). Nenhuma divergência de regra: o que a conferência pediu foi só o meu próprio código (o teste do baralho supunha todas as cartas visíveis, e parte do baralho começa virada para baixo). O `server/` não mudou: o pedido de cor é um `SelectOption` comum, e o `card_guess` público e os eventos do palpite passaram pelas visões da conferência.

**Lote 7 (08/12):** o Dodger (a sobra do lote 4) está pronto. As 2 partidas contra o Brogan batem inteiras, com as visões por jogador (3.066 e 1.579 decisões, 7.941 comparações de contrato) e a fixture de cobertura também (6 partidas, 5.260 comparações), na primeira rodada de conferência, sem divergência de regra. A `dodger-brogan` foi regravada para trazer o campo `coverage`. Em escala (`gravar_cobertura.py Dodger --dry-run --seed-base 900 --salvar-todas` e `TRACE_DIR`): as 576 candidatas batem inteiras (1.046.221 comparações de contrato). Partidas aleatórias (`HEROES=Dodger,Rowenna,Brogan SEEDS=600`, 12 mesas, 7.200 partidas): 9,1 milhões de decisões sem parada (a Necromancy pergunta a casa 927 vezes e o lacaio 348; a Death Trap, 3.097). Mutação: ignorar o `REPEAT_PREVENTION` em `can_repeat_action` só é acusado pela caça em escala (ver "Não coberto").

**Widget (lote 7, 08/12):** pronto. As 2 partidas contra o Brogan batem inteiras com as visões (1.043 e 1.262 decisões, 3.996 comparações de contrato) e a fixture de cobertura também (3 partidas, 4.722 comparações; 18 de 18 efeitos, 178 de 178 itens). A `widget-brogan` foi regravada para trazer o campo `coverage`. Uma divergência apareceu, e só nas visões (o contrato de pedidos passava): o texto da primeira seleção do `_move_pyro_steps` é "Select Pyro to move", e o Rust usava o "Select Pyro" das outras (corrigido em `src/effects/widget.rs`; o CRC da visão do Widget na decisão 462 da semente 303 acusou). Em escala (`--seed-base 900`): as 576 candidatas batem inteiras (1.207.710 comparações). Aleatórias (`HEROES=Widget,Rowenna,Brogan SEEDS=600`, 7.200 partidas): 10,0 milhões de decisões sem parada.

**Mrak (lote 7, 08/12):** pronto. As 2 partidas contra o Brogan batem inteiras com as visões (1.210 e 2.594 decisões, 6.547 comparações de contrato) e a fixture de cobertura também (3 partidas, 4.960 comparações; 17 de 17 efeitos completos, 173 de 173 itens). As duas fixtures foram regravadas (`regravar_fixtures.py`) para trazer as visões e o campo `coverage`. Nenhuma divergência: os 17 efeitos, o lote de fichas da Stone Grip (com e sem fichas no tabuleiro) e o escudo de descarte bateram de primeira. Em escala (`--seed-base 900`): as 576 candidatas batem inteiras (1.239.766 comparações); nelas o escudo (DISCARD_SHIELD) recebeu o descarte forçado 60 vezes e foi oferecido na reação de defesa 566 vezes, contadas com uma sonda temporária (já tirada). Aleatórias (`HEROES=Mrak,Rowenna,Brogan SEEDS=600`, 7.200 partidas): 9,6 milhões de decisões sem parada. Com o Mrak, a lista de heróis prontos mudou e o `tests/leak.rs` passou a jogar uma mesa nova (Bain contra Misa, o palpite do Bain revela uma carta da mão dela): o teste acusava vazamento, mas o Python publica esse reveal de propósito (`GUESSED_CARD_REVEALED` é exceção de nome em `events_for_viewer`, e `card_guess` está na visão de todos). Falhava igual na `main` (`ef3c270`) com essa mesa. O teste agora trata como pública a carta de um palpite já revelado enquanto ele está na mesa; o motor não mudou.

**Trinkets (lote 7, 08/12):** pronta (último herói do lote 7). As 2 partidas contra o Brogan batem inteiras com as visões (1.108 e 1.582 decisões, 4.646 comparações de contrato, 8.070 mensagens de visão) e a fixture de cobertura também (3 partidas, 4.956 comparações; 18 de 18 efeitos completos, 121 de 121 itens, a ultimate ligada). As duas fixtures foram regravadas (`regravar_fixtures.py`) para trazer as visões e o campo `coverage`. As cartas bateram de primeira; o que a caça em escala achou foi uma divergência de peça (abaixo). Em escala (`--seed-base 900`): as 576 candidatas batem inteiras (1.128.495 comparações). Aleatórias (`HEROES=Trinkets,Rowenna,Brogan SEEDS=600`, 7.200 partidas): 9,5 milhões de decisões sem parada (a escolha da casa da Turret 97.103 vezes, a das Barriers 21.311, o canhão 2.595, a repetição do ataque 76, o descarte ou derrota 636). Mutação (o herói refeito com a peça quebrada de propósito): o bônus dos canhões (2 e 3), a repetição da Steam Discharge, a aura da Barrier (+1), o Emergency Protocol, a Self-Destruct que tira a Turret, as duas escolhas da Perfected Design, as três da Salvage Parts, as duas da Rapid Redeployment e o Early Prototype são acusados pelas fixtures commitadas. Só a caça em escala acusa a derrota do Grid sem cartas (`discard_or_defeat`) e a segunda repetição da Flame Belcher; o caminho do defensor do `PRE_ACTION_DISCARD` nem ela acusa (abaixo, em "Não coberto").

**A divergência da Trinkets:** Silverarrow contra ela. A Turret ao lado do alvo contava como unidade no `CountMatchFilter` (o "alvo isolado" da Clear Shot, da Snap Shot e da Opportunity Shot) e no filtro de casa da carga (`ChargeAnchor`), e o Rust negava o alvo e a ação de ataque que o Python dava (8 pedidos diferentes nas 576 candidatas, todos Silverarrow contra Trinkets, que as 5 partidas commitadas não têm). O Python conta só `get_unit` (herói e lacaio) ou `get_units_and_tokens` (com `include_tokens`): a Turret nunca. Os dois filtros agora pulam a `EntityKind::Turret`; teste `count_match_and_charge_anchor_ignore_the_turret`. Quem escrever um laço novo sobre todas as entidades do tabuleiro precisa decidir o que a Turret é (a Turret só existe com a Trinkets na partida). O `tests/leak.rs` também precisou de um ajuste, de teste e não de motor: com a Trinkets na lista de prontos a mesa Brynn e Trinkets contra Mrak e Bain acusava um vazamento, mas a "High Ground" do Bain (escondida) tem o mesmo nome da "High Ground" da Brynn (na mão dela, à vista). O nome de uma carta escondida agora não vale se o destinatário vê outra carta com esse nome; os ids seguem valendo.


**Ursafar (lote 8, 08/12):** pronto. As 2 partidas contra o Brogan batem inteiras com as visões (2.553 e 1.103 decisões, 6.290 comparações de contrato, 10.968 mensagens de visão) e a fixture de cobertura também (6 partidas, 5.713 comparações; 18 de 18 efeitos completos, 122 de 122 itens, a ultimate ligada). As duas fixtures foram regravadas (`regravar_fixtures.py`, `gravar_cobertura.py`) para trazer as visões e o campo `coverage`. As cartas bateram de primeira. A caça em escala (`--seed-base 900`) achou uma divergência, de peça e não de carta: o pedido de upgrade leva a carta inteira (`Card.model_dump`, `wire::card_json`) e o `enraged_active_override` saía sempre `false`; depois do nível 8 o Python o tem `true` em todas as cartas do Ursafar (o pedido `UPGRADE_PHASE` diferia em 4 das 576 candidatas, todas já com o Ursafar no nível 8). Agora o campo segue a conta da ultimate (`rules::has_unbound_fury`), com teste. Em escala: as 576 candidatas batem inteiras (1.128.021 comparações de contrato). Aleatórias (`HEROES=Ursafar,Rowenna,Brogan SEEDS=600`, 7.200 partidas): 9,9 milhões de decisões sem parada.

**Não coberto**, com o motivo:

- **Ignatia, `imminent_eruption` e `loosely_aimed_firebolts`:** 3 itens de 195. O passo `FlipTieBreakerCoinStep` da repetição da `imminent_eruption` (a ultimate vira a moeda) e a seleção "Target a different enemy hero in range, not in a straight line" da `loosely_aimed_firebolts` rodaram em alguma das 576 candidatas e o teto de 6 partidas cortou. A seleção "Target an adjacent minion" da `imminent_eruption` (o "pode repetir num lacaio") nenhuma candidata cobriu: ela exige o jogador aceitar a repetição e ter um lacaio inimigo ao lado do alvo. As três rodam nas partidas aleatórias (o pedido aparece em 21 e 9 partidas).

- **Rowenna, `defend_the_innocent`, `RetrieveCardStep`:** o passo só roda se o jogador escolhe a carta do descarte (a seleção é opcional, `active_if_key`). A seleção rodou 1 vez nas partidas escolhidas e foi pulada; nenhuma das 576 candidatas escolheu a carta. O `RetrieveCardStep` roda em outras cartas (`feat_of_bravery`, `paragon_of_valor`) e bate.
- **Brynn, `die_hard`, `RetrieveCardStep`:** a mesma escolha opcional ("You may retrieve a discarded attack card"). Alguma candidata cobre, o teto de 6 partidas a cortou.
- **Swift, pagamento do `MINION_DEFEAT_BOUNTY` (`combat::award_minion_defeat_bounties`):** a `mark_for_death` e a `hunting_season` rodam nas fixtures (criam o efeito), mas nenhuma partida commitada derrota um lacaio no raio com o efeito ativo: quebrar o pagamento de propósito passa nelas. A caça em escala (576 candidatas) acusa, e `tests/pieces.rs` (`minion_defeat_bounty_pays_the_beneficiary_in_radius`) confere o valor, o teto de `max_value` e a conta contra a derrota sem o efeito.
- **Cutter, `a_fistful_of_coins`, fronteira das 13 moedas:** a fixture `cutter-cobertura` termina com a vitória solo, mas trocar `>=` por `>` em `CheckSoloWin` passa (o ouro pulou de 12 ou menos para 14 ou mais). A fronteira (12 não vence, 13 vence) e o fim da partida com `winner_type` HERO e `Session::winner` estão em `tests/pieces.rs` (`solo_win_ends_the_game_for_one_hero`).
- **Tigerclaw, `cloak_and_daggers`, a repetição da ação básica:** 7 itens de 143 (`CheckContextConditionStep`, `CountStep`, `CreateEffectStep`, `PlaceUnitStep`, a seleção "Select an empty space within N spaces to blend into", `RangeFilter` e `TerrainFilter`). A carta é de nível 8 e o efeito só reconstrói o ataque básico (`blink_strike`, dourada) ou a habilidade básica (`blend_into_shadows`, prateada) quando elas são a primária e o jogador aceita repetir; nem as 1.728 candidatas do Python chegam lá. A mecânica (refazer o efeito com `ExcludeIdentity(último alvo)`) está em `tests/pieces.rs` (`cloak_and_daggers_repeats_the_basic_attack_without_the_last_target`); o ramo da habilidade básica não tem teste.
- **`ChooseCardColorStep` (Tali, NebKher):** nenhum herói do lote 6 o usa; só tem teste direto (`choose_card_color_asks_the_five_colors_of_the_named_player`). Os dois heróis o conferem quando chegarem.
- **`public_revealed_cards` (conhecimento só da IA do Python):** não é portado (nenhum evento nem visão o lê).
- **Dodger, `shield_of_decay`, `build_defense_steps`:** 1 item de 85. A defesa primária é rara nas candidatas (as irmãs `vampiric_shield` e `aegis_of_doom` rodaram 1 vez cada nas 6 partidas da fixture, e a `shield_of_decay` nenhuma nas 1.152 que o Python gerou), mas as três dividem o mesmo código (`spawn_point_defense` em `effects/dodger.rs`) e a defesa dela, com e sem os 2 nascimentos vazios no raio e com a Tide of Darkness, está em `tests/pieces.rs` (`dodger_area_modifier_and_spawn_point_defense`).
- **`REPEAT_PREVENTION` (Dodger, `enfeeblement`):** as fixtures commitadas criam o efeito, mas não o consultam de modo visível: ignorar o efeito em `can_repeat_action` passa nas fixtures do Dodger e do Tigerclaw (mutação feita em 08/12). A caça em escala (576 candidatas) acusa na decisão 422 da semente 900, e a consulta (escopo, imunidade, ação repetida) está em `tests/pieces.rs` (`repeat_prevention_blocks_the_enemy_heroes_in_scope`).
- **Trinkets, o `ResolvePreActionDiscardStep` do defensor (`combat.rs`):** nunca roda com um efeito no alcance, nem nas fixtures nem nas 576 candidatas da caça (desligar o caminho passa nas duas). O Disruptor vale "neste turno", o da própria Trinkets, e nele um herói inimigo só defende se alguém ataca, o que uma carta da Trinkets não faz no mesmo turno. Só tem teste direto (`pre_action_discard_spends_on_a_discard_and_defeats_only_without_cards`: a chave `DefenderId` acha o herói, e derrotado ele não aborta o ataque), contra a leitura do Python.
- **Trinkets, a derrota do Grid sem cartas e a 2ª repetição da Flame Belcher:** só a caça em escala os acusa (as fixtures commitadas rodam os passos sem chegar ao ramo); a derrota também tem teste direto.
- **`build_steps` das ultimates (`power_overwhelming` da Misa, `one_man_army` do Brogan e as outras):** a ultimate é passiva, o motor nunca a joga e os ganchos de passos dela não são chamados; ficam fora da conta (os outros ganchos dela, passiva e aura, entram). O que ela faz mora nas outras cartas e no motor, e o item `ult ativa` mostra que o herói jogou no nível 8 ou mais (a `fabled_lance` da Rowenna é assim).
- **Dentro de um passo:** a unidade é o gancho, o passo e o filtro, não o ramo. Um `CheckDistance` que só deu "sim", ou um `Comparison::Gt` trocado por `Ge` num caso de borda que nenhuma partida visita (testado com a `thunder_shot` da Misa), passa. Quem precisa do ramo escreve o teste dele em `tests/`.
- **Mutação:** trocar no Rust um filtro (`Filter::enemy()` por `friendly()` no `blue_discard` da Misa) ou um campo (`RetrieveCard` sem a chave do herói na Rowenna) é pego pela fixture de cobertura do herói e por mais nenhuma fixture.

A mecânica própria da Misa, o movimento antes da ação (`PRE_ACTION_MOVEMENT`, `ResolvePreActionMovementStep`), está em `engine/steps/movement.rs`.

### O que a etapa 1 da fundação entregou

Peças prontas para os lotes 1, 2 e 13. "Partida" quer dizer conferida contra o Python pelas partidas gravadas; "teste" quer dizer testada direto em `tests/pieces.rs` contra a leitura do Python, à espera da partida do herói que a usa.

| Python | Rust | Conferência |
|---|---|---|
| `CountStep(target_type=UNIT, filters=[...], output_key=k)` | `CountStep::units(vec![...], Key::K).into()` | partida (Rowenna) |
| `CollectUnitsStep(filters=[...], output_key=k)` | `CountStep::collect(vec![...], Key::K).into()` | teste |
| `ForEachStep(list_key=l, item_key=i, steps_template=[...])` | `ForEach::new(Key::L, Key::I, vec![...]).into()` | teste; por partida só a lista vazia (Wasp, Kinetic Repulse sem inimigo ao lado), com itens só nas aleatórias |
| `MultiSelectStep(target_type=UNIT, prompt="X", output_key=k, max_selections=n, filters=[...])` | `MultiSelect::units("X ({}/{})", Key::K, n, vec![...]).into()` (o texto já com o fim que o passo acrescenta) | teste; por partida só sem candidatos (Wasp, Kinetic Repulse), o pedido só nas aleatórias |
| `MayRepeatNTimesStep(max_repeats=n, ask=False, ...)` | `MayRepeat { ask: false, ..MayRepeat::times(n, passos) }` | `once` por partida; `times`: por partida os pedidos "(0/2 done)" e "(1/2 done)" (Wasp, Center of Mass; Sabina, Path to Victory), com a repetição tomada; `ask` sem teste |
| `CheckUnitTypeStep(unit_key=k, expected_type="HERO", output_key=o)` | `Step::CheckUnitType { unit: UnitRef::Key(Key::K), expected: UnitKind::Hero, output_key: Key::O }` | partida (Rowenna) |
| `CheckDistanceStep` | `Step::CheckDistance { unit_a, unit_b, operator, threshold, output_key }` | partida (Misa, 2 vezes) e teste |
| `CheckUnitFiltersStep`, `ComputeHexStep`, `AddContextValueStep`, `CombineBooleanContextStep`, `RecordTargetStep`, `CheckTargetDefeatedStep` | as variantes de `Step` com o mesmo nome | teste; o `CheckUnitFilters` por partida (Brynn, 4 vezes) |
| `RecordHexStep(unit_id=...)`, `SwapUnitsStep(unit_a_key=...)` | `Step::RecordHex { unit: UnitRef::Id(e), .. }`, `Step::SwapUnits { unit_a: UnitRef::Key(k), .. }` | partida (Misa) |
| `CheckContextConditionStep(operator=...)` | os seis operadores em `Comparison` | `Eq` e `Ge` por partida |
| `CountCardsStep(card_container=c)` de quem age ou de outro herói | `Step::CountCards { hero: UnitRef::Actor, card_container: CardContainer::C, output_key }` | partida (descarte) |
| `RetrieveCardStep(card_key=c, hero_key=h)` | `Step::RetrieveCard { card_key, hero_key: Some(Key::H) }` | `None` por partida; com chave só nas aleatórias |
| `DefeatUnitStep(victim_key=k, killer_id=..., assist_multiplier=n)` | `Step::DefeatUnit { victim: UnitRef::Key(Key::K), killer, assist_multiplier: n }`; o caso comum é `Step::defeat(vítima, quem)` | por chave: partida (Misa); o multiplicador só nas aleatórias |
| `AndFilter(filters=[...])` | `Filter::And(vec![...])` | sem teste próprio (irmão do `Or`) |
| `CountMatchFilter(sub_filters=[RangeFilter(max_range=1, origin_hex_key=ORIGIN_HEX_KEY), ...], min_count=n)` | `Filter::count_match(vec![Filter::near_candidate(1), ...], n)` | partida (Misa) |
| `RangeFilter(origin_hex_key=k)` | `RangeFilter { origin_hex_key: Some(Key::K), .. }` | partida (Misa, pelo `CountMatch`); com casa do contexto, sem teste |
| `CardsInContainerFilter(container=c, min_cards=a, max_cards=b)` | `Filter::cards_in(CardContainer::C, a, b)` | partida (Rowenna, no ensaio do menu) |
| `AdjacencyFilter(target_tags=["ENEMY", "HERO"])` | `Filter::Adjacency(&[Tag::Enemy, Tag::Hero])` | partida (Rowenna, no ensaio do menu) |
| `RelativeDistanceFilter`, `StraightLinePathFilter(pass_through_obstacles=True)` | `Filter::RelativeDistance`, `Filter::StraightLinePath { pass_through: true, .. }` | partida (Misa, `>`; Wasp, `==` na órbita) |
| `BetweenHexesFilter` | `Filter::BetweenHexes { from_hex_key, to_hex_key }` | partida (Misa), só o caso sem ninguém no caminho; com alguém, só nas aleatórias |
| `HasUnresolvedCardFilter`, `NotInStraightLineFilter` | as variantes de `Filter` com o mesmo nome | `NotInStraightLine`: partida (Wasp, Mass Telekinesis); `HasUnresolvedCard`: sem teste |
| `build_on_block_steps`, `should_offer_passive`, `get_action_prevention_reason` | `on_block_steps`, `should_offer_passive`, `prevents_action` no trait `HeroEffects`; `defense_steps` e `on_block_steps` recebem `stats` | `defense_steps` e `on_block_steps` (Wasp): teste (`projectile_cards_block_only_ranged_attacks`) e aleatórias, nenhuma gravada defendeu com essas cartas; `should_offer_passive` e `prevents_action`: sem herói portado que os use |
| `get_stat_auras`, `get_movement_aura` | nada a escrever: saem inteiros de `data/effects.json` (`EffectInfo::stat_auras`, `moves_through_obstacles`) | teste (as 3 ultimates que têm aura) |
| `get_passive_configs` (duas passivas numa carta) | já vinha dos dados (`EffectInfo::passives`) | sem herói que use |

Ainda da etapa 1:
- **Tipo de efeito ativo sem consulta** (`ILLUSION_MINION_EQUIVALENCE`, `ENRAGED`, `EQUILIBRIUM`; `PETRIFY` e `DELAYED_TRIGGER` saíram na etapa 2): criar um para com "não portado" (`EffectType::has_no_query`), em vez de o efeito ser ignorado. Quem portar a consulta tira o tipo da lista.
- **Chaves de contexto** sem teto de 256 (`Key` deixou de ser `repr(u8)`).
- **Faltavam de F2**, e vieram: `HasStraightLineDestinationFilter` (etapa 2), `AdjacentToTerrainFilter`, `ClearLineOfSightFilter` e `SameDirectionFromOriginFilter` (lote 5; ver "O que o lote 5 entregou").
- **F10** (`AREA_STAT_MODIFIER`, `IMMUNITY_ENEMY_ACTIONS`, `DOUBLE_ITEMS`): as três consultas seguem sem partida que as exercite de modo visível. A Misa cria o `AREA_STAT_MODIFIER` (1 vez nas gravadas; o evento e o estado conferem), mas não é atacada no mesmo turno: a conferência dela passa mesmo com a consulta ignorando o valor (teste de mutação feito em 07/12). As três têm teste direto em `tests/pieces.rs` (`active_effect_queries_without_a_game`), contra a leitura do Python. A partida que as confere vem com Cordelia, Dodger e Tali (`AREA_STAT_MODIFIER`; a Trinkets já o confere com a aura da Barrier: trocar o +1 por 0 quebra a conferência, mutação de 08/12), Emmitt, Hanu, Snorri e Whisper (`IMMUNITY_ENEMY_ACTIONS`) e Min (`DOUBLE_ITEMS`); vale gravar uma partida dirigida em que o efeito mude uma defesa.
- **`PRE_ACTION_MOVEMENT`** saiu da lista dos tipos que param: a Misa o cria e as partidas dela o conferem.

### O que a etapa 2 da fundação entregou

Peças prontas para os lotes 3, 4 e 12 (fichas, passos de encerramento, lacaios e zonas). Mesma legenda da etapa 1; "aleatórias" quer dizer que o caminho só roda nas partidas aleatórias, sem parada. Os heróis de prova são o Wuk (lote 3) e a Xargatha (lote 4), os dois prontos: as 2 partidas de cada batem inteiras (Wuk 1.318 e 2.745 decisões, 7.176 comparações de contrato; Xargatha 666 e 1.833, 4.296) e 1.800 aleatórias com cada um (2,5 milhões de decisões) não param. "Mutação" quer dizer que a peça foi quebrada de propósito para ver se a conferência acusa.

| Python | Rust | Conferência |
|---|---|---|
| `PlaceTokenStep(token_type=T, hex_key=h, output_key=o, owner_key=k, existing_token_key=e, is_immune=b)` | `PlaceToken { output_key: Some(Key::O), ..PlaceToken::new(TokenType::T, Key::H) }`; sem ficha livre, pede qual tirar e coloca de novo | partida (Wuk: 221 colocações, 186 pedidos de qual árvore tirar); `owner_key`, `existing_token_key` e `is_immune`: sem teste |
| `RemoveTokenStep(token_key=k)` | `Step::RemoveToken { token: UnitRef::Key(Key::K) }`; leva junto os efeitos presos à ficha (`source` ou `scope.origin`) | partida (Wuk, custo de tirar árvore) e teste |
| `MoveTokenStep(token_key, destination_key, range_val)` | `MoveToken::new(Key::T, Key::D, n)` | teste |
| `TokenTypeFilter(token_type=T)` | `Filter::TokenType(Some(TokenType::T))` | partida (Wuk) |
| fim da rodada: saem as fichas que não persistem (Zombie, Pyro e Tree ficam) | `end_phase::clear_tokens`, `TokenType::persists_end_of_round` | árvore que fica: partida (Wuk); a que sai: teste |
| ação de limpar com ficha ao lado | `engine/steps/cards.rs` (`clear`: `MultiSelect` e `RemoveToken`) | partida (Wuk, 10 pedidos) |
| lacaio ou herói que nasce em casa com ficha (a ficha sai) | `end_phase.rs` | sem teste |
| ficha imune a ações inimigas | `Entity::immune`, `Bound::Immunity` | sem teste |
| `MoveSequenceStep(pass_through_obstacles, force_straight_line, force_full_distance)` | `MoveSequence { pass_through: true, force_straight_line: true, ..MoveSequence::new(herói, n, Key::D) }` | linha reta atravessando: partida (Wuk, Trample); `force_full_distance`: sem teste |
| `PushUnitStep(source_key=k)` | `Step::PushUnit { source_key: Some(Key::K), .. }` | sem teste (Mortimer) |
| `MINION_BATTLE_EXCLUSION` | `end_phase::battle_exclusion_reductions` | teste; a partida do Wuk cria o efeito, mas passa com a redução zerada (mutação) |
| `CreateEffectStep(effect_type=DELAYED_TRIGGER, finishing_steps=[...])` | `ActiveEffect { finishing_steps: vec![...], ..ActiveEffect::new(EffectType::DelayedTrigger, ..) }` em `create_effect_step` | fim da rodada: partida (Xargatha, 12 gatilhos, nunca com lacaio ao lado: a seleção obrigatória aborta até o fim dos passos, e sem essa fronteira a conferência quebra); com vítima: teste e aleatórias |
| `end_turn` com passos de encerramento, `AdvanceTurnStep(expire_effect_ids)` | `phases::end_turn`, `Step::AdvanceTurn { expire }` | teste |
| `FinishedExpiringEffectStep` | `Step::FinishedExpiringEffect` (fronteira do aborto, como `ConfirmResolution`) | partida (mutação) |
| `PETRIFY` | as restrições são as genéricas; "conta como terreno": `rules::is_terrain_hex` | restrições: partida (Xargatha, mutação); terreno: teste, porque nenhum filtro portado lê terreno assim |
| `CountAdjacentEnemiesStep(output_key, multiplier, subtract)` | `Step::CountAdjacentEnemies { .. }` | teste; as partidas passam com o bônus zerado (mutação) |
| `MinionTypesFilter(minion_types=[...])` | `Filter::MinionTypes(&[MinionType::..])`; com ilusão para em "não portado" | aleatórias; por partida só sem candidato |
| `BattleZoneFilter`, `SpawnPointTeamFilter(friendly=...)` | `Filter::BattleZone`, `Filter::SpawnPointTeam { friendly }`, com a Tide of Darkness (`filters::has_tide_of_darkness`) | partida (Dodger, Necromancy e Necromastery) e teste (Tide of Darkness) |
| `SpawnPointFilter(minion_only=...)`, `AdjacentSpawnPointFilter(battle_zone_only=..., minion_only=...)` | os campos com o mesmo nome | partida (Whisper, Creeping Shadow e Shadow Step; Dodger, Dread Razor e Death Trap) |
| `HasStraightLineDestinationFilter(distance, max_distance, pass_through_obstacles)` | `Filter::HasStraightLineDestination { .. }` | partida (Ignatia, Searing Heat e Scorching Blaze); Emmitt: sem teste |
| `ExcludeIdentityFilter(exclude_keys=[...])` com casas no contexto | `Bound::Exclude` compara também a casa do candidato (`Cand::Tile`) com `Val::Hex` | partida (Mortimer, Awaken: cada Zombie numa casa diferente das anteriores) |
| `StraightLinePathFilter(origin_key=k)` | `Filter::StraightLinePath { origin_key: Some(Key::K), .. }` (a origem: `origin_id`, depois `origin_key`, depois quem age) | partida (Ignatia, mover um herói em linha reta) |
| `MoveUnitStep(crossed_obstacles_output_key=c, success_output_key=s)` | `MoveUnit { crossed_obstacles_key: Some(Key::C), success_key: Some(Key::S), .. }`; `success_key` sai antes de cada tentativa e também quando o passo é pulado (`Step::on_skip`, chamado pelo motor) | partida (Ignatia, Path of Ashes) |
| `PlaceTokenTrailStep(token_type, origin_hex_key, dest_key, owner_key, excluded_hexes_key)` | `PlaceTokenTrail { .. }`: uma ficha em cada casa da linha reta, com a origem e sem o destino, sem as casas de `excluded_hexes_key`; sem estoque, o dono tira as que faltam antes | partida (Ignatia, 90 colocações de Magma nas gravadas); a falta de estoque: sem teste |
| `EQUILIBRIUM` | só a Ignatia o lê (`equilibrium_active` em `effects/ignatia.rs`); saiu de `EffectType::has_no_query` | partida (Ignatia, 51 escolhas de face e 2 da repetição nas gravadas) |
| `UnitOnSpawnPointFilter` | `Filter::UnitOnSpawnPoint` | partida (Whisper, Seeds of Fear) |
| `_count_empty_spawn_points(state, hero_id, radius, minion_only=...)` (Dodger) | `filters::count_empty_spawn_points`; com a Tide of Darkness conta toda casa livre; sem zona de batalha, 0 | partida (Whisper, Crimson Trail; Dodger, os rituais e as defesas); Tide of Darkness: teste |
| `ForceDefenseCardMovementStep(defender_key=k)` | `Step::ForceDefenseCardMovement { defender_key: Key::K }` (`engine/steps/cards.rs`): o defensor, se puder, faz a ação de movimento da carta com que defendeu (descarte ou jogada), em linha reta e a distância toda: `lifecycle_without_piece` (o `build_card_action_lifecycle` sem `ChooseActingPiece` e sem `AFTER_RESOLVE_CARD`) dentro de `SetActor` e de `RestoreActionContext { other_hero_action: true }` | partida (Whisper, Swift Justice contra o Brogan; mutação: com o passo desligado a conferência acusa) |
| `_clear_to_pending_combat` (aborto numa ação com `defense_card_id` e `is_primary_defense` no contexto) | `engine::clear_to_pending_combat`: com `ResolveCombat` na pilha antes de uma fronteira, descarta a reação até ele (e o `SetActor` logo acima, que devolve a vez ao atacante) e deixa a batalha resolver; sem `ResolveCombat` (a defesa já resolveu: o movimento forçado da Whisper, por exemplo, aborta sem destino), segue o caminho comum. Antes era `not_ported!` sempre que as duas chaves estavam no contexto | teste (`abort_during_a_primary_defense_keeps_only_the_pending_combat`); partida: o caminho sem batalha (1 das 576 candidatas da Whisper parava ali), o com batalha só no teste |
| `move_restrictions(steps)` | `steps::move_restrictions`: os pares [campo, verdadeiro] no lugar do dicionário; vai para `basic_action_move_restrictions` de uma ação básica, também na repetição | sem teste (só importa para o Tigerclaw e para movimento forçado com carta básica) |

O que os lotes 3, 4 e 12 ainda não encontram:
- **Lote 3:** feito (Mortimer e Ignatia prontos; as peças novas estão na tabela acima, no fim). O Zombie persiste e o `source_key` do empurrão do Mortimer seguem sem teste próprio (a partida do Mortimer passa por eles).
- **Lote 4:** feito (Whisper pronta no lote 4; o Dodger fechou no lote 7: `RespawnMinionAtHexStep`, `GainItemStep` e a consulta de `REPEAT_PREVENTION`, na tabela do lote 7).
- **Lote 12:** Gydion: as magias (`CastSpellStep`, `PrepareSpellbookStep`, `RemovePreparedSpellsStep`, `WishSequenceStep`, gatilho `BEFORE_PREPARE_SPELLBOOK`), `RespawnMinionAtHexStep`, `RestoreSpentLifeCounterStep`, `CanBePlacedByActorFilter`, a consulta de `ATTACK_IMMUNITY` e a ficha Familiar.
- **Fichas, para lotes de depois:** `PlaceTokenBatchStep` (o lote do Emmitt traz o filtro de casa dele; o resto já veio com o Mrak), `effective_token_type` (NebKher, Mind Grip), efeito preso a ficha (`token_id`: Min e Tali; o da Trinkets veio no lote 7 e o `token_bound` já existe) e minas no `MoveUnit` e no `PushUnit`. Os `finishing_steps` não resolvem `color_key` na criação (`resolve_steps`): nenhum herói portado usa.
- **Conferência com fichas:** o lado Rust da foto (`src/engine/snapshot.rs`) já lê o estado das fichas (`token_state`: dono, imune, virada, atravessável), as chaves de contexto que ninguém lê (`saved_actor_id`, `rollback_reanchor_pending`) e refaz os `finishing_steps` do DELAYED_TRIGGER pela carta. Com as fixtures de hoje, a Xargatha chega a 440 de 440 trechos; com uma foto regravada com `token_state`, o Wuk chega a 595 de 595. Falta o gravador (`tools/conferencia/trace_games.py`, `snapshot`): gravar `token_state` = `{id: [dono ou null, is_immune_to_enemy_actions, is_facedown, is_passable]}` de cada ficha do `token_pool`, deixar de marcar "ficha no tabuleiro" e regravar as fixtures. Ainda pulam a foto: os outros valores de contexto, os marcadores colocados ("marcador X") e os `finishing_steps` que dependem de valores da carta na criação.

### O que a etapa 3 da fundação entregou

Peças para os lotes 5 a 11 (ação aninhada, cartas na mesa, marcadores, deslocamento em dupla). Mesma legenda das etapas 1 e 2. O herói de prova é a Garrus (lote 5), pronta: as 2 partidas batem inteiras (1.631 e 1.768 decisões, 5.848 comparações de contrato, 595 trechos sem pular nenhum) e 12.000 aleatórias com Garrus, Wuk, Xargatha, Arien e Brogan (18 milhões de decisões) não param. Nenhum herói do F8 coube nesta etapa: os marcadores só têm teste direto.

| Python | Rust | Conferência |
|---|---|---|
| `PerformPrimaryActionStep(card_key=k, hero_id=h)` | `Step::PerformPrimaryAction { card_key: Key::K, hero: Some(h), exclude_target_key: None }`; os valores da carta saem depois de trocar o contexto (o `performing_card=card` do Python) | partida (Garrus, Battle Fury: 13 ofertas; mutação: sem os passos aninhados a conferência quebra) |
| `push_action_context`, `restore_action_context`, `RestoreActionContextStep` | `Ctx::push_action_context`, `Ctx::restore_action_context` (pares [chave, valor] das presentes), `Step::RestoreActionContext` | teste; as partidas passam sem trocar o contexto (mutação), porque nada da Garrus lê essas chaves |
| aborto dentro da ação aninhada (`_clear_to_finalize`, `_discard_aborted_step`, `other_hero_action`) | `engine::clear_after_abort` | teste |
| viagem rápida ou limpar no lugar da primária (`REPERFORM_OFFERS_REPLACEMENT`) | `engine/steps/cards.rs` (`replacement_action`), pedido "Choose an action to perform on {}" | aleatórias (10 pedidos em 100 partidas Garrus × Wuk); sem partida gravada |
| `exclude_target_key` (`_inject_exclusion_filter`) | `engine/steps/cards.rs` (`inject_exclusion`) | partida (Swift, Bullet Time; Widget, Fight as One) |
| `get_performing_card` (ataque básico, auras de carta) | `State::performing_card` | teste (ataque básico) |
| `SelectStep(card_container=PLAYED)` | `SelectStep::card(.., CardContainer::Played)` | partida (Garrus, Chilling Howl) |
| `DiscardCardStep(source=PLAYED)`; `discard_source` "PLAYED" só para carta resolvida | `combat::discard_card` | partida (a Battle Fury só vale com "PLAYED") |
| `PushUnitStep(ignore_obstacles=True)` | `Step::PushUnit { ignore_obstacles: true, .. }` | teste; as partidas passam sem a opção (mutação) |
| `charge_anchor_filter(heroes_only=True)` | `Filter::ChargeAnchor { heroes_only: true }` | teste; idem (mutação) |
| `PlaceMarkerStep(marker_type, target_key, value)`, `RemoveMarkerStep`, `state.markers` | `Step::PlaceMarker { marker, target_key, value }`, `Step::RemoveMarker { marker }`, `State::markers` (um de cada tipo) | teste |
| `MARKER_EFFECTS` (Venom e Poison no ataque, defesa e iniciativa) | `rules::computed_stat`, item 4 | teste |
| Bounty (+1 vida na derrota); marcadores voltam na derrota e no fim da rodada | `combat.rs` (derrota), `end_phase_cleanup` | teste |
| `HasMarkerFilter(marker_type)` | `Filter::HasMarker(MarkerType::..)` | teste |
| `CoDirectionalDragStep` | `Step::CoDirectionalDrag { keys, ignore_path_obstacles, anchor_is_token }` | partida (Widget, Drag Off e Carry Away, âncora ficha); teste com âncora ficha (Widget) e com âncora unidade (Hanu) |
| `CoMoverValidHexFilter` | `Filter::CoMoverValidHex { anchor_key, partner_key, ignore_path_obstacles }` | teste |

O que os lotes 7 a 11 ainda não encontram (pela ficha de `catalogar_herois.py`, sem o que a etapa 3 e o lote 5 portaram e sem as consultas que o Rust já tem):
- **Lote 7:** Widget: feito (a ficha Pyro e o gatilho `AFTER_MOVEMENT` já existiam; só vieram `Filter::CardIn` e `Filter::InStraightLineFrom`). Mrak: feito (o lote de fichas, a reta de fichas, a ultimate, os dois filtros e o escudo de descarte). Trinkets: feito (a Turret, o `PRE_ACTION_DISCARD` e o efeito preso à Barrier). O lote 7 está completo.
- **Lote 8:** Ursafar: feito (`CheckUnitOnBoardStep`, `SpendAdditionalLifeCounterStep`, `ENRAGED` e a ultimate, ver "O que o lote 8 entregou"). Snorri: runas (`ChooseRuneStep`, `PlaceRunesStep`, `RuneType`), `SnapshotAdjacentHeroesStep`, `SwapItemCardStep`, `ContextIdsFilter`, gatilho `BEFORE_DEFENSE`.
- **Lote 9:** Min: `ApplyAfterAttackCardTextStep`, `ConvertCardToItemStep`, `LOS_BLOCKER`, minas no movimento e no empurrão, fichas Grenade e Smoke Bomb, gatilho `AFTER_ATTACK`. Tali: `DirectionalMoveUnitsStep`, fichas Ice e Totem (efeito preso a ficha), gatilho `AFTER_ATTACK`.
- **Lote 10:** Hanu: `ScheduleActionControlStep`, `ScheduleJourneyReturnStep`, `SetCardInitiativeStep` e a consulta de `CONTROL_NEXT_ACTION`. Emmitt: `PlaceTokenBatchStep`, `ResolveTurnStartHexStep`, `HasResolvedCardFilter`, `HasTurnStartPositionFilter`, `RemainedInPlaceFilter`, `REVERSED_INITIATIVE`, a ficha Glitch.
- **Lote 11:** NebKher: `PerformCardActionStep` (a variante do F4 com `token_type_override` e `skip_markers`), `LaughStep`, `SwapResolvedCardsStep`, `AdjacentToTokenFilter`, `HasPreviousSlotCardFilter`, `AFTER_CARDS_PLAYED_TRIGGER`, ilusões e topologia (o `ClearLineOfSightFilter` de hoje para com "não portado" diante de uma ilusão no caminho).
- **F10 (consultas prontas sem partida):** `AREA_STAT_MODIFIER` (Tali; a Trinkets já o confere na aura da Barrier), `IMMUNITY_ENEMY_ACTIONS` (Snorri, Emmitt), `DOUBLE_ITEMS` (Min).

### O que o lote 5 entregou

Peças novas no motor para Swift, Cutter e Silverarrow (os três prontos; ver "Lote 5" acima). Mesma legenda das etapas anteriores; "teste" é `tests/pieces.rs`, "mutação" é a peça quebrada de propósito e acusada pelas fixtures commitadas.

| Python | Rust | Conferência |
|---|---|---|
| `AdjacentToTerrainFilter(is_adjacent)` | `Filter::AdjacentToTerrain { is_adjacent }` (`filters/hex.rs`): a borda do mapa conta como terreno | partida (Swift; mutação) e teste |
| `ClearLineOfSightFilter(blocked_by_units, blocked_by_terrain, blocked_by_obstacles)` | `Filter::ClearLineOfSight { .. }` (`filters/geometry.rs`): terreno e obstáculo bloqueiam, só herói e lacaio contam como unidade (ficha não); ilusão no caminho é `not_ported!` (Min, NebKher) | partida (Cutter, `grappling_bolt`; mutação) e teste |
| `SameDirectionFromOriginFilter(origin_id, origin_hex_key, reference_key)` | `Filter::SameDirectionFromOrigin { origin, origin_hex_key, reference_key }` (`filters/geometry.rs`) | partida (Cutter, `tumble_shot` e a investida; mutação) e teste |
| `EffectManager.award_minion_defeat_bounties` (`MINION_DEFEAT_BOUNTY`) | `combat::award_minion_defeat_bounties`, nos dois pontos de derrota de lacaio (a derrota e a proteção de lacaio sem quem proteja) | teste e caça em escala; as fixtures commitadas não pagam (ver "Não coberto") |
| `FastTravelSequenceStep(require_zone_change)`, `FastTravelUnitStep` | `Step::FastTravelSequence { unit, require_zone_change }`, `Step::FastTravelUnit { .. }`; o campo `card` sem uso saiu | partida (Silverarrow, `shoot_and_scoot`) |
| `CheckSoloWinStep(threshold)` e `TriggerGameOverStep(individual_winner_id=...)` | `Step::CheckSoloWin { hero_key, threshold }`; `combat::Winner::{Team, Hero}`, `State::individual_winner`, `Victory::AFistfulOfCoins`; o `GAME_OVER` leva `winner_type` HERO e o id do herói; `Session::winner` devolve o id (guardado uma vez por processo: `intern`, no máximo um por herói do pool) | partida (`cutter-cobertura`, semente 303, e 15 das 576 da caça: o fim bate com o vencedor individual) e teste |
| `CheckZoneChangeStep` | `Step::CheckZoneChange { unit_key, before_hex_key, output_key }` | partida (Cutter, `walk_the_plank`; mutação) e teste |
| `ComputeDistanceStep` | `Step::ComputeDistance { unit, other, hex_key, output_key }` | partida (Silverarrow, `lead_astray` e `divert_attention`; mutação) e teste |
| `MoveTowardTargetStep` | `Step::MoveTowardTarget { target_hex_key, unit }`: vai em linha reta até a casa ao lado, sem linha reta ou já ao lado não faz nada | partida (Cutter, `grappling_bolt`; mutação) e teste |
| `MOVEMENT_AURA_ZONE` (`grants_pass_through_obstacles`) | `ActiveEffect::grants_pass_through_obstacles`, lido no começo do `MoveSequence` (`movement_aura_zone_grants_slow`: no escopo, efeito ativo, sem imunidade); a foto do ponto de retomada traz o campo | partida (Silverarrow, `trailblazer`; mutação) |
| gatilhos `AFTER_PRIMARY_ACTION` e `BEFORE_ACTION` | já disparados pelo motor (`action_checks_before/after`); só os ganchos `should_offer_passive` e `passive_steps` do herói | partida (Cutter, `legend_of_the_skies`; Silverarrow, `wild_hunt`) |

O `State` continua com 648 bytes no lugar e 34 blocos no heap; o `ActiveEffect` (128), o `Step` (32), o `Filter` (32) e o `Frame` (56) têm o mesmo tamanho de antes. Medida da régua no fim do "Régua de velocidade".

### O que o lote 6 entregou

Peças novas no motor para Takahide, Tigerclaw e Bain (os três prontos; ver "Lote 6" acima), que fecham o F6 (cartas). Mesma legenda das etapas anteriores; "teste" é `tests/pieces.rs`, "mutação" é a peça quebrada de propósito e acusada pelas fixtures commitadas.

| Python | Rust | Conferência |
|---|---|---|
| `SwapCardStep(target_card_key, source_card_key, hero_id/hero_key)` | `Step::SwapCard { target, source_key, hero_key }` (`steps/cards.rs`): as duas cartas trocam de lugar, de estado e de face | partida (Takahide) e teste (`swap_card_exchanges_places_state_and_face`) |
| `SwapWithDeckCardStep` | `Step::SwapWithDeckCard { hero, outgoing, incoming_key, facedown_if_from_discard_or_resolved }`: a carta em jogo volta ao baralho e a do baralho ocupa o lugar dela | partida (Takahide, as douradas) e teste (`deck_swap_and_deck_counts`) |
| baralho (`card_container=DECK`) no `SelectStep`, no `CountCardsStep` e no `CardsInContainerFilter` | `CardContainer::Deck`: o baralho é a lista mestra do herói (`game.heroes[h].deck`, todas as cartas dele), por isso a seleção vem com `card_states`; parte dele começa virada para baixo | partida (Takahide) e teste |
| filtros de carta do `SelectStep`: `card_colors`, `card_color_key`, `card_is_basic`, `card_states`, `card_containers`, `selected_card_color_key` | campos de `SelectStep`: cor, ação e estado são `EnumSet` (um `u16`), o segundo lugar é `card_then` (o Python aceita uma lista; nenhum efeito usa mais de dois). O `SelectStep` continua com 128 bytes (ver a régua) | partida (Takahide; Tigerclaw, `evade`) e teste |
| `ForceDiscardByColorStep(victim_key, color, color_key, output_key)` e `immunity_source_id` do `ForceDiscardStep` | `Step::ForceDiscardByColor { .. }` pergunta só as cartas da cor, e a vítima sem carta da cor não descarta; `ForceDiscard` e `ForceDiscardOrDefeat` ganharam `immunity_source` | partida (Takahide) e teste (`force_discard_by_color_asks_only_for_cards_of_that_color`) |
| `ChooseCardColorStep` | `Step::ChooseCardColor { output_key, player_key, prompt }`: as cinco cores como `SelectOption`, de quem responde | só teste (nenhum herói do lote o usa) |
| `StealCoinsStep` | `Step::StealCoins { victim_key, amount, amount_key, output_key }`: tira só o que a vítima tem, o `GOLD_GAINED` leva o motivo "steal" | partida (Tigerclaw) e teste (`steal_coins_takes_only_what_the_victim_has`); mutação: o raio do roubo |
| `GuessCardColorStep` e `RevealAndResolveGuessStep` | `Step::GuessCardColor`, `Step::RevealAndResolveGuess` (`steps/selection.rs`): o palpite e a revelação, `State::card_guess` (público, com as tentativas de `_record_guess_attempt`) e os eventos `CARD_SELECTED_FOR_GUESS` e de carta revelada. A revelação marca a fronteira do desfazer (`Key::RollbackReanchorPending`) | partida (Bain, 6 partidas; mutação: sem a marca a conferência quebra) e teste (`guess_card_color_and_reveal_mark_the_undo_boundary`) |
| `ValidateRepeatStep` e `can_repeat_action` | `Step::ValidateRepeat { and_with_key, output_key }`, `utility::can_repeat_action` (o `MayRepeatOnce` e o gancho `should_offer_passive` da Tigerclaw usam a mesma função); `REPEAT_PREVENTION` entrou no lote 7 (Dodger) | partida (Tigerclaw) e teste (`validate_repeat_combines_the_repeat_rule_with_a_flag`) |
| `TerrainFilter(is_terrain)` e `SpaceBehindEmptyFilter(origin_id)` | `Filter::Terrain { is_terrain }` e `Filter::SpaceBehindEmpty { origin }` (`filters/hex.rs`, `filters/geometry.rs`) | partida (Tigerclaw) |
| `EMPTY_HEX_OBSTACLE` (Takahide) | `rules::is_denied_empty_hex`, lido pelo custo de entrar numa casa: a casa vazia a até `range` da posição de quem criou o efeito é obstáculo para o time contrário (a distância é a de cubo; com topologia, `not_ported!`) | partida e caça em escala (Takahide, `spinning_blade` e `blade_helix`) |
| `on_ultimate_unlocked` (Takahide, `ready_for_war`) | gancho `HeroEffects::on_ultimate_unlocked`, chamado por `end_phase.rs` no nível 8: a prateada volta ao baralho e as douradas do baralho vão para a mão | partida (Takahide, nível 8) |
| `PlaceMarkerStep(marker_type, target_id)` e a ordem dos marcadores em `state.markers` | `Step::PlaceMarker` recebe um `UnitRef` (o alvo é o herói de quem joga na defesa da `close_call`, ou o escolhido na `dead_or_alive`); `State::marker_order` guarda a ordem da primeira colocação (a visão lista os marcadores nela, e o `RemoveMarker` avisa como o Python) | partida (Bain) |
| `card_guess` e marcadores na visão pública | `view.rs` lê os dois do estado | CRC das visões das 6 partidas do Bain |

O `State` passou de 648 para 656 bytes no lugar (`marker_order` e `card_guess`); o `ActiveEffect`, o `Step` (32), o `Filter` (32) e o `Frame` (56) ficaram iguais, e o `SelectStep` voltou aos 128 bytes de antes: a primeira versão dos filtros novos o deixava em 192 (`Vec<Color>`, lista de lugares, lista de estados), com 4.375 bytes no heap e 6.457 por decisão; com os conjuntos de bits e `card_then` a alocação voltou aos números da base. Medida da régua no fim do "Régua de velocidade".

### O que o lote 7 entregou

Peças novas no motor para o Dodger (a sobra do lote 4), o Widget, o Mrak e a Trinkets (ver "Lote 7" acima). Mesma legenda das etapas anteriores; "teste" é `tests/pieces.rs`, "caça" é a caça em escala (`--seed-base 900`).

| Python | Rust | Conferência |
|---|---|---|
| `RespawnMinionAtHexStep(team, unit_key / lane_bound, hex_filters)` | `Step::RespawnMinionAtHex(Box<RespawnMinionAtHex>)` (`end_phase.rs`, junto do `ReturnMinionToZone`): dois modos. `unit_key` (modo antigo, Gydion no lote 12) só pergunta a casa; `lane_bound` (Dodger) pergunta a casa e depois, se a reserva da faixa tem mais de um tipo que a zona comporta, o lacaio (`Key::LaneRespawnHex` guarda a casa entre as duas perguntas). O estoque é por faixa e a folga é por tipo de lacaio; casa fora de zona de batalha (Tide of Darkness) usa a reserva toda | partida (Dodger, Necromancy e Necromastery) e teste (`respawn_minion_at_hex_places_the_minion_in_both_modes`); o modo antigo só tem o teste |
| `GainItemStep(hero_key, stat_type, amount)` | `Step::GainItem { hero_key, stat, amount }` (`cards::gain_item`): soma ao item do atributo (na ordem em que o atributo entrou) e emite `ITEM_GAINED` | partida (Dodger, Darkest Ritual) e teste (`gain_item_stacks_by_stat_and_counts_in_the_computed_value`) |
| `can_repeat_action` com `REPEAT_PREVENTION` (Enfeeblement) | `utility::can_repeat_action(game, st, actor)` ganhou o ator (o Python passa `hero.id` na passiva do Tigerclaw) e a consulta do efeito: no escopo, sem imunidade e barrado pelo efeito, não repete | caça (mutação: ignorar o efeito é acusado só por ela) e teste (`repeat_prevention_blocks_the_enemy_heroes_in_scope`) |
| `_is_adjacent_to_empty_spawn_in_battle_zone` e a Tide of Darkness (`_has_tide_of_darkness`) | `filters::hex::adjacent_to_empty_spawn_in_battle_zone`, `has_tide_of_darkness` (já havia), lidos ao montar os passos como no Python | partida (Dodger, Dread Razor e Death Trap) e teste (a Tide: `dodger_area_modifier_and_spawn_point_defense`) |
| `AREA_STAT_MODIFIER` (Weakness e Enfeeblement: −4 e −6 de ataque nos heróis inimigos no raio) | `create_effect_step` com `stat_type` e `stat_value`; a consulta (`rules::computed_stat`) já existia | partida (Dodger) e teste (a Weakness, dentro e fora do raio) |
| `SelectStep(allowed_card_ids=[...])` | `Filter::CardIn(Box<[CardId]>)`: só as cartas da lista passam (outro candidato nunca); a lista é a de quando o passo foi montado, como no Python | partida (Widget, `dragon_knight` e `fight_as_one`) |
| `InStraightLineFilter(origin_key=k)` | `Filter::InStraightLineFrom { origin_key }`: a origem é a unidade guardada no contexto (o Pyro), sem valor nela quem age | partida (Widget, as respirações) |
| `PlaceTokenBatchStep` (lote de N fichas, tudo ou nada) | `Step::PlaceTokenBatch(PlaceTokenBatch { batch: &'static TokenBatch })` (`markers.rs`). O `TokenBatch` é o que o Python guarda em `slot_filters`/`key_prefix`: o tipo da ficha, as chaves das casas (uma por ficha), a origem e a âncora do `FarthestEmptyAdjacentFilter`. Só esse filtro de casa foi portado (a Stone Grip é o único uso); o lote do Emmitt traz o dele. Cabe? Mais fichas que o estoque, ou nenhuma atribuição de casas (a busca `Search` conta as casas das fichas que as remoções liberariam), e o passo termina sem pedir nada (aborta se obrigatório). Estoque curto: o dono tira as fichas que faltam antes de qualquer colocação, cada remoção só entre as que deixam o lote caber; depois uma escolha de casa e um `PlaceToken` por ficha | partida (Mrak, `stone_grip`, com e sem Rock no tabuleiro) e teste (`place_token_batch_removes_the_supply_first_and_skips_when_it_does_not_fit`) |
| `HexBatchCompletableFilter` e `TokenRemovalCompletableFilter` | `Filter::BatchCompletable { batch, slot }` e `Filter::RemovalCompletable { batch, remaining }` (`filters/hex.rs`, a busca em `markers.rs`): a mesma busca do Python, vaga por vaga, com `free`, `removable` e `budget`; as casas que a hipótese esvazia entram no `FarthestEmptyAdjacentFilter` por parâmetro (no Python, a chave `BATCH_FREED_HEXES_KEY` do contexto) | partida (Mrak) e teste |
| `FarthestEmptyAdjacentFilter` | `Filter::FarthestEmptyAdjacent { origin, anchor_key, occupied }` (`filters/geometry.rs`): só as casas vazias ao lado da âncora (`Tile.is_obstacle`: terreno ou ocupada, sem PETRIFY) mais longe da origem; `occupied` são as chaves das vagas de antes | partida (Mrak) e teste (`farthest_empty_adjacent_follows_the_chosen_hexes_of_the_batch`) |
| `MaxEmptySpacesInLineFilter` | `Filter::MaxEmptySpacesInLine { origin, max_empty }`: só as casas do meio da reta, no mapa e vazias para quem anda (`is_obstacle_for_actor`; o Python usa isso desde a versão de regras 9, `ROLLING_STONE_SKIPS_DENIED_SPACES`) | partida (Mrak, `rolling_stone` e `strolling_stone`) e teste |
| `PlaceTokensInLineStep` | `Step::PlaceTokensInLine(Box<PlaceTokensInLine>)`: as 3 primeiras casas livres da reta (o `count=3` da Fissure, o único uso), pulando obstáculo até a borda; estoque curto: tira e roda de novo (a ficha tirada pode ter ocupado uma casa); guarda a lista das casas | partida (Mrak, `fissure`) e teste |
| `OfferRockUltimateStep` | `Step::OfferRockUltimate(OfferRockUltimate { hex_keys, hexes_key })`: no nível 8, uma vez por turno, pergunta; "Apply" faz cada herói inimigo ao lado de uma Rock do grupo (e não imune) descartar uma carta | partida (Mrak, nível 8) e teste (`offer_rock_ultimate_asks_once_and_makes_the_adjacent_enemy_discard`) |
| DISCARD_SHIELD (`get_active_shield_cards`, `restrict_played_to_shields`) | `active::active_shield_cards`, `SelectStep::restrict_played_to_shields`. `ForceDiscardStep` oferece a mão e, depois dela, as cartas-escudo da mesa (a da vez inclusive); `ReactionWindowStep` acrescenta as cartas-escudo com defesa depois das da mão. `DiscardCardStep` já achava a carta na mesa e o efeito sai com ela (`expire_by_card`). Os dois `not_ported!` do tipo saíram | partida (Mrak: 60 descartes forçados e 566 reações, na caça) e teste (`discard_shield_card_takes_the_forced_discard_and_the_defense`) |
| `PlaceTurretStep` e `RemoveTurretStep` (a Turret, `TURRET_ID`, um `BoardEntity` que não é unidade nem ficha) | `EntityKind::Turret` (`domain/state.rs`), uma só por partida com a Trinkets, criada com a partida logo depois dos heróis (o Python a registra na primeira colocação; no Rust ela existe sempre e "registrada" é `Entity.owner.is_some()`). `State::turret()` a acha pela varredura (sem campo novo: o `State` fica nos 656 bytes). `Step::PlaceTurret { hex_key, owner, output_key }` e `Step::RemoveTurret { output_key }` (`steps/markers.rs`): `BoardEntityPlaced`/`BoardEntityRemoved` com `entity_kind` `turret`; casa ocupada ou fora do mapa aborta o passo obrigatório, tirar uma Turret fora do tabuleiro também. Ela conta como obstáculo pela ocupação da casa, e nenhuma seleção a oferece (`board_candidates`: `UNIT` e `UNIT_OR_TOKEN` a excluem); sem dono ela não aparece na visão (`board_entities`) | partida (Trinkets, as 2 fixtures) e teste (`turret_is_a_single_obstacle_that_moves_and_leaves_the_board`) |
| `PRE_ACTION_DISCARD` (`ResolvePreActionDiscardStep`, o Disruptor) | `Step::ResolvePreActionDiscard(Box<PreActionDiscard>)` (`steps/cards.rs`), na frente da ação primária do herói inimigo no raio da Turret: na vez dele (`lifecycle_without_piece`, aborta se ele foi derrotado) e como defensor (`combat.rs`, depois do `ResolvePreActionMovement`). Cada efeito vale uma vez (lista `processed`): com carta na mão o efeito sai e o `ForceDiscard` pergunta; sem carta, o `discard_or_defeat` (Grid) o derrota e o efeito fica | partida (Trinkets) e teste (`pre_action_discard_spends_on_a_discard_and_defeats_only_without_cards`) |
| Efeito preso a ficha (`token_id`: a aura da Barrier) | `ActiveEffect.token_bound` (o `token_id` do Python), criado por `active::create_token_effect_step`: sem carta, com a ficha como origem do escopo; as varreduras por duração (`collect_turn_expiry`, `expire_effects`) e `expire_by_source` o pulam, e ele sai só com a ficha (`remove_token_from_board`). `ActiveEffect.discard_or_defeat` é o campo do Grid | partida (Trinkets, `deployable_barrier` e `deployable_bastion`) e teste (`token_bound_effect_lives_and_dies_with_its_token`) |

### O que o lote 8 entregou

Peças novas no motor para o Ursafar e o Snorri (ver "Lote 8" acima). Mesma legenda das etapas anteriores; "teste" é `tests/pieces.rs`, "caça" é a caça em escala (`--seed-base 900`).

| Python | Rust | Conferência |
|---|---|---|
| `CheckUnitOnBoardStep(unit_key, output_key)` | `Step::CheckUnitOnBoard { unit_key, output_key }` (`utility::check_unit_on_board`): `True` com a unidade da chave no tabuleiro, senão `None` (a chave existe com `None`) | partida (Ursafar, `prey_drive`) e teste (`check_unit_on_board_tells_a_removed_unit_from_a_present_one`) |
| `SpendAdditionalLifeCounterStep(victim_key, amount)` (a Tear) | `Step::SpendAdditionalLifeCounter { victim_key, amount }` (`combat::spend_additional_life_counter`): tira a vida do time da vítima, nunca abaixo de 0, e emite `LIFE_COUNTER_CHANGED` com o alvo e o motivo `additional_life_counter`; sem vidas o time perde (`GAME_OVER` com `annihilation` sai do passo, e o `TriggerGameOver` o repete ao encerrar) | partida (Ursafar, `tear`) e teste (`spend_additional_life_counter_takes_a_life_and_can_end_the_game`, com o fim da partida) |
| `EffectType.ENRAGED` | `EffectType::Enraged` (efeito da própria rodada, só do dono, `Point`), sem consulta própria: as cartas leem o efeito ao montar os passos (`ursafar::is_enraged`), como o Python. `has_no_query` ficou só com a ilusão da NebKher | partida (Ursafar, 18 efeitos) e `tests/active.rs` |
| `Card.enraged_active_override` (a Unbound Fury, nível 8) | sem campo: é a conta "o herói tem a Unbound Fury e está no nível 8" (`rules::has_unbound_fury`), porque o Python liga o campo em todas as cartas dele ao abrir a ultimate e nunca o desliga. `rules::card_is_active` (efeito ativo, ou a carta resolvida com a ultimate) alimenta a visão (`view::card_view`) e `wire::card_json` (o `card_details` do pedido de upgrade). O ponto de retomada só é pulado se o Python discordar da conta (`trace_games.py`) | partida (Ursafar, nível 8) e teste (`unbound_fury_makes_every_resolved_card_active`); **a caça achou** o `card_json` com o campo sempre `false` |
| `SelectStep(card_is_active=True)` (a Angry Roar: "uma carta com efeito ativo") | `SelectStep::card_is_active: Option<bool>` (um `bool` a mais, coube no preenchimento: `SelectStep` segue com 128 bytes) | partida (Ursafar, `angry_roar`) |

### O que a F1a entregou (visão por jogador)

- `src/domain/view.rs`: a visão inteira de `views.py` (`view::build`), com a carta completa e a mascarada (o que os outros veem de uma carta virada ou na mão), `effective_initiative`, `is_active` (um efeito ativo com `source_card` igual à carta), `spell_rank`, `difficulty_stars`, `title` e os itens de antes do upgrade (`State::upgrade_reveal`). A construção é por `Pieces` (tabuleiro e herói à parte, ver `docs/pesquisa/servidor-rust.md` 4.5).
- `src/domain/visibility.rs`: `events_for` (o filtro de eventos do Python), `request_for` e `awaiting`.
- `src/engine/starting_positions.rs`: só a parte que a visão lê das posições iniciais (`position_view`: as casas e os aliados possíveis em R1T1, até o herói comprometer carta). Aplicar a troca e os pedidos pendentes são da F11; `requests` sai sempre vazio.
- A visão **não** roda no treino: o `State` só ganhou `upgrade_reveal` (8 bytes, preenchido quando um herói sobe de nível) e a régua não mudou (ver abaixo).
- Fora do que os heróis prontos exercitam: marcadores na visão, `split_axis`/`split_value`/`named_color` do efeito (constantes) e `card_reveal` (sempre `null`, Cordelia). O primeiro herói que precisar confere pelo CRC.

### Como escrever um passo

- Uma variante em `steps::Step` com o nome da classe do Python sem o `Step`, e um comentário com o arquivo da referência. A função do passo mora em `src/engine/steps/<arquivo do Python>.rs`.
- Poucos campos: variante com campos nomeados (`Step::PushUnit { .. }`). Muitos campos opcionais: um `struct` próprio com `Default` igual aos padrões do Python (`MoveUnit`) ou um `new(obrigatórios)` (`AttackSequence`, `SelectStep`), mais um `impl From<...> for Step`.
- Duas formas de chamar o mesmo passo do Python (id fixo ou chave) são uma variante só, com `UnitRef`/`HeroRef`/`CardRef`.
- Os campos de `GameStep` ficam em `engine::Base`: `pending` (`pending_input`), `optional` (`not is_mandatory`), `active_if` e `skip_if`.
- A função do passo recebe os campos, `base`, `game` e `st`, e devolve um `StepResult`:
  - `StepResult::done()`: terminou;
  - `StepResult::then(passos)`: terminou e empilha estes (o primeiro roda primeiro);
  - `st.ask(Request::new(tipo, quem, texto, opções))`: pede uma decisão (ver "Como escrever um pedido"). A resposta chega em `base.pending` e o passo roda de novo do começo;
  - `StepResult::abort()` e `StepResult::abort_if(obrigatório)`: aborta a ação.
- Todo `GameEvent` que o passo emite no Python é um `st.emit(..)` no mesmo ponto (ver "Como emitir um evento").
- Uma linha no despacho (`Step::resolve`).

### Como emitir um evento

Onde o Python devolve `events=[GameEvent(...)]`, o Rust chama `st.emit` com os mesmos campos, na mesma ordem:

| Python | Rust |
|---|---|
| `GameEvent(event_type=GameEventType.UNIT_MOVED, actor_id=unit, from_hex=a, to_hex=b, metadata={"range": r})` | `st.emit(\|\| GameEvent::new(EventType::UnitMoved).actor(unit).from(a).to(b).meta("range", r))` |
| `metadata={"reason": "kill"}` | `.meta("reason", "kill")` (texto fixo) |
| `metadata={"card_id": card.id, "card_name": card.name}` | `.meta("card_id", V::Card(c)).meta("card_name", V::CardName(c))` |

- O evento é escrito dentro de um fecho (`|| ...`): com a partida fora do ar (treino, busca, ensaio) ele nem é montado. Por isso, o que o evento precisa do estado de **antes** (de onde a unidade saiu) é guardado numa variável antes de mexer no estado, e o fecho só copia valores.
- `actor`, `target`, `from` e `to` aceitam o valor ou um `Option`. As casas são `Hex`.
- Os valores de `metadata` são números, `bool`, `Option<i32>` (vira `null`), `Team`, `Action`, texto fixo ou um `wire::V` (`V::Unit`, `V::Card`, `V::CardName`, `V::Hex`, `V::Effect`...). Os ids só viram texto na borda (`wire::event_json`). Dicionário dentro de `metadata` (o `rune_slots`) ainda não existe em `wire::Meta`: quem precisar acrescenta.
- A ordem importa: dois eventos do mesmo passo saem na ordem do Python, e o evento de um passo que depois aborta também sai (o `process_stack` do Python guarda os eventos antes de olhar o aborto).
- O ensaio só quer saber se saiu algum evento: `st.emit` marca isso sozinho. Não existe mais `StepResult::event()`.
- Tipo de evento novo: os 38 do Python já estão em `wire::EventType`.

### Como escrever um pedido

`Request::new(tipo, quem, texto, opções)` segue a ordem do `create_input_request` do Python.

- **Texto fixo:** a `&'static str`, copiada letra a letra do Python. O frontend reconhece alguns pedidos pelo texto.
- **f-string:** `Prompt::with("Team {}, choose a minion to remove ({} remaining).", &[V::Team(time), V::Int(n)])`. Cada `{}` é um `{...}` do Python, na ordem (no máximo 4). O valor diz como o Python o escreveria: `V::Hero(h)` é o id do herói, `V::Unit(e)` o id da entidade, `V::UnitName(e)` o nome, `V::CardName(c)` o nome da carta, `V::Team`, `V::Action`, `V::Int`, `V::Signed` (com sinal, o `{:+d}`) e `V::Offered` (a lista das opções do pedido). O texto só é montado na borda (`Prompt::render`); o motor não aloca nada por ele.
- **`can_skip=True`:** `.skippable(true)`.
- **O que só quem mostra o pedido usa** vai dentro de `.live(st, |r| ...)`, que só roda com a partida no ar:
  - o texto e os números de cada opção (`InputOption.text` e `.metadata`): `r.info(opções.iter().map(|o| OptionInfo::new(texto).meta("type", ..).meta("value", ..)))`, na ordem das opções. Sem isso o texto da opção é o padrão (o id; "Yes", "No", "Confirm");
  - as chaves a mais do pedido (o `**context` do Python): `r.context("attack_value", valor)`, com o nome do Python.
- **Os campos de cada tipo** (`valid_options`, `candidates`, `valid_hexes`, `options`, `player_ids`, `players`) saem de `wire::request_json`, que copia o `InputRequest.to_dict()`. Tipo de pedido novo: um caso lá.
- **A ordem das opções é a do Python.** O frontend mostra nessa ordem e o bot desempata pela primeira. De onde ela vem:
  - casas: a ordem do dicionário `Board.tiles`, que é `Board::py_order` (as casas de cada zona na ordem do conjunto `Zone.hexes` do CPython, zona a zona). O `SelectStep` de casa já usa. O terreno de fora das zonas sai de uma união de conjuntos no Python e aqui fica em ordem de id: nenhuma escolha portada o oferece;
  - unidades e fichas: a ordem das chaves de `entity_locations`, que é `st.board_order()` (quem entra no tabuleiro vai para o fim, quem só muda de casa fica onde está; a posição fica em `Entity::rank`). O `SelectStep` de unidade e `end_phase::units_in_zone` já usam;
  - cartas, números e ações: a ordem em que o Python monta a lista. Onde o Python percorre um `set` de outra coisa, use `src/py.rs`; se não der, pare e relate em vez de inventar uma ordem.

### Ligado e desligado

O que só o jogo ao vivo precisa é ligado por partida e, desligado, não custa nada (regra do `CLAUDE.md`):

- `st.events = Events::on()` liga a coleta; o servidor leva os eventos a cada comando com `st.take_events()`. O padrão é desligado.
- **Desfazer:** `Session::new(game, st, GameOptions { undo })`. Ligado, a sessão guarda **uma** foto (`State` clonado, numa `Arc`, ~5 KB) e o `request_id` da âncora, e o pedido do dono do turno leva `can_rollback`. Desligado (o padrão do motor), `manage_rollback` sai na primeira linha: nenhuma cópia, `can_rollback` nunca aparece e `ROLLBACK` responde `No rollback snapshot available`. O servidor liga por padrão (`GOA2_UNDO=0` desliga). O treino não cria sessão, então não passa por nada disto. A marca de fronteira e o congelamento (`Key::RollbackReanchorPending`, `Key::RollbackFrozen`) são do motor e valem ligado ou desligado.
- **Log de decisões** (F5): `GOA2_REPLAY=0` desliga. Ligado, o servidor grava uma linha por lance aceito em `replays/<id>.jsonl` (abre, acrescenta e fecha; sem `fsync`) e **não guarda o log na memória** (só um contador); rewind e histórico leem do arquivo. Desligado, nenhum arquivo é criado, a partida não volta depois de reinício e o rewind responde `no_replay`. O treino não cria sessão, então não passa por nada disto. O `replay.rs` do motor não toca em disco.
- `st.live()` diz se está ligado. Desligado, `st.emit` não monta o evento e `Request::live` não monta os textos das opções nem o contexto.
- A ordem das opções e o texto do pedido (que não aloca) são iguais ligado ou desligado.
- O texto impresso e a imagem das cartas ficam fora do `CardDef`, numa tabela lida na primeira consulta (`data::card_print`).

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
- Tipo de efeito ativo que nenhuma carta portada cria (topologia, barreira, LOS_BLOCKER, PRE_ACTION_DISCARD, CONTROL_NEXT_ACTION...) para com "não portado" onde é consultado (`active::has_type`), em vez de ganhar campos que ninguém preenche. Tipo que nenhuma consulta lê para já na criação (`EffectType::has_no_query`).
- Os outros pânicos (`unreachable!`, `assert!`, `unwrap` de invariante) são defeito do motor, não entrada.

### Dados embutidos

`data/heroes.json`, `data/effects.json` e `data/maps/*.json` entram no binário (`include_str!`): `data::heroes()`, `Board::builtin("forgotten_island")` e a tabela de efeitos não leem disco, e o programa roda sozinho em outra máquina. Para atualizar, rode os exports de `tools/conferencia/` e recompile. Mapa ou heróis de outro lugar entram por `Board::from_json` e `data::heroes_from_json`.

A partida guarda, por carta, o que a tabela de efeitos diz dela (`Game::effect(carta)`): o jogo não procura efeito por texto.

### O ensaio

O ensaio (`src/engine/probe.rs`) roda numa cópia do estado com `probe_depth + 1` (no Python a profundidade fica fora do estado).

## Armadilhas já encontradas

- **Números dos lacaios:** o Python os cria percorrendo o conjunto `Zone.hexes`, e a ordem de um `set` vem do hash e da tabela interna do CPython. `py::set_order` imita essa ordem exatamente.
- **Números das fichas:** as 35 fichas ganham número antes dos lacaios, na ordem do `TokenType`. As 4 minas recebem números juntas, com os tipos embaralhados por `random.Random("goa2:mine-supply:<semente>")`.
- **Nascimento por casa:** `Board.get_spawn_point` devolve o **primeiro** nascimento da lista naquela casa, e a casa guarda o **último**.
- **Quem age** (`current_actor_id`) pode ser um lacaio: a defesa põe o defensor como ator (`SetActorStep`).
- **Desempate de iniciativa:** a moeda só vira **depois** do turno do vencedor de um empate entre times. A ordem de `unresolved_hero_ids` é a ordem dos compromissos no planejamento, e a ordenação por iniciativa é estável.
- **Dois `_matches_affects_filter`:** o de `stats.py` (proteção de lacaio, AREA_STAT_MODIFIER) conta quem criou em FRIENDLY_UNITS; o de `validation_effects.py` (proibição, movimento, deslocamento) não, e sem time só ALL_UNITS passa. Por isso o Bulwark cria duas linhas (FRIENDLY_UNITS e SELF). `active.rs` tem os dois.
- **Efeito gasta número de entidade:** o id `eff_e_N` sai de `next_entity_id`.
- **`json!` copia:** um valor que não é literal passa de novo por `serde_json::to_value`, uma cópia profunda. Para pôr um `Value` já montado dentro de outro, `Value::from` ou a macro `obj!` de `view.rs`.
- **Ordem do `board.tiles` fora das zonas:** o Python itera `holes | padding_hexes`, um `set` do CPython; `py::union_order` imita a inserção, o redimensionamento e a união dele (`board.rs` o usa). As casas das zonas seguem `py_order`.
- **Filtro de eventos:** só `metadata` é mexido; `source: "alternative_timelines"` e outros textos que não são carta batem com id de ultimate e o Python os apaga também. A visibilidade é a do estado depois do comando.
- **Heróis e `own`:** a visão de um herói só tem duas formas (do dono e dos outros). O espectador vê todos como "outros".
- **Desfazer e a marca de fronteira:** o motor apaga `RollbackReanchorPending` no pedido de ação do dono do turno, e a sessão precisa saber se ela estava de pé *antes* disso (então a foto de antes caiu). Por isso a sessão chama `process_stack_anchored`, que devolve esse fato; `process_stack` (o treino) é o mesmo laço com a pergunta desligada em tempo de compilação. Hoje só o `RevealAndResolveGuessStep` do Bain põe a marca por dentro (`Step::RevealAndResolveGuess`, `tests/pieces.rs`: `guess_card_color_and_reveal_mark_the_undo_boundary`); faltam a mina disparada em `movement.py` (Min) e a carta revelada em `cards.py` (`RevealHandCardStep`, só da Cordelia, fora). Quem portar um deles faz `st.ctx.set(Key::RollbackReanchorPending, Val::Bool(true))` no passo e a sessão já trata.
- **Desfazer e eventos:** a foto é tirada depois de `take_events` (sem eventos dentro), e `rollback` devolve a foto e roda a pilha de novo; os eventos do resultado são só os dessa rodada. O pedido volta com o `request_id` da âncora, que fica junto da foto. O `ROLLBACK` recusado não restaura a transação da sessão (descarta a foto velha antes de recusar, como o Python); `Live::mutate` só devolve o `State`.
- **`request_id` e rewind:** o id do pedido é derivado da semente, de um contador e do `epoch` da sessão (o número de `ov_rewind` do log). Assim um reinício reproduz o id do pedido aberto e um rewind dá ids novos (um id de antes do rewind não vale depois). Quem refaz uma partida (`replay::rewind`/`restore`) passa o `epoch` certo; sessão criada à mão começa em 0.
- **O log só se grava depois de o motor aceitar** o lance, com a rodada e o turno de **antes** dele. Registro recusado nunca entra, e por isso refazer não precisa tratar recusa.
- **Conferir um log no Python:** `register_all_effects()` (de `goa2.bootstrap`) antes de `build_session_from_setup`, senão as cartas não têm efeito e a partida refeita pula toda habilidade (o servidor registra na subida, o script solto não). O pedido em aberto, no Python, vem de `session.advance(None).input_request`; ele não está em `state.input_stack`, mas na `execution_stack`.
- **`ConfirmResolutionStep`** pede um `CHOOSE_ACTION` com a opção única `CONFIRM` ao fim de cada turno. É mais da metade das decisões gravadas.

## Régua de velocidade

Partidas aleatórias por segundo num núcleo (`tools/regua/`), Arien × Brogan, partida longa, forgotten_island, sementes 1-20:

| Data | Motor | Partidas/s | Rodadas/s | Decisões/s | Observação |
|---|---|---|---|---|---|
| 07/12/2026 | Python (`ludoroo-ai` `dc95744`, 3.14) | 0,788 | 39,8 | 1.125 | cpu 5; a gêmea (13) tinha ~9% de uso do RustRover |
| 07/12/2026 | Rust (`worktree-esqueleto` `8c529a5`, release) | 145,0 | 7.323 | 207.138 | ~184× o Python; cpu 5 a 98% para a régua, a gêmea (13) a 31% (outras sessões); 30 s, 218 passadas. Conferência do coordenador logo depois, com mais carga: 112,5 partidas/s |

| 07/12/2026 | Rust (`padroes-rust` `b486ffa`, release), depois da passada de padrões | 204,3 | 10.317 | 291.836 | antes e depois medidos alternados na mesma hora, 30 s cada, cpu 5 a 100%: base (`2e922b0`) 154,0 e 151,4 partidas/s; depois 204,3 e 184,8 (+22% a +33%). Em 16 rodadas de 3 s com a ordem sorteada, a passada mediana foi de 211,8 para 277,5 mil decisões/s (+31%) e a melhor de 240,7 para 310,4 mil |

| 07/12/2026 | Rust (`contrato-no-motor`, release, 1 unidade de compilação), com eventos e pedidos completos | 232,7 | 11.751 | 332.413 | coleta de eventos **desligada** (o treino). Medidos alternados, 3 rodadas de 10 s, cpu 5 a 100%, passada mediana em mil decisões/s: antes como estava (`96a7f20`, 16 unidades) 319,0 / 319,5 / 322,3; antes com 1 unidade 328,4 / 331,8 / 327,9; depois desligada 332,0 / 332,4 / 333,8; depois **ligada** (`--events`) 327,0 / 327,0 / 324,7 (~2% abaixo da desligada) |

| 07/12/2026 | Rust (`fundacao-1`, release), depois da etapa 1 da fundação, da Rowenna e da Misa | 208,9 | 10.549 | 298.394 | Arien × Brogan, coleta desligada. Medidos alternados, 3 rodadas de 10 s, cpu 5 a 100%, passada mediana em mil decisões/s: antes (`cefc368`) 292,6 / 295,9 / 299,4; depois 296,3 / 298,4 / 298,6. Melhor passada: antes 310,2 / 314,3 / 313,5; depois 315,1 / 312,9 / 312,7. Iguais dentro do ruído: a etapa não deixou Arien × Brogan mais lento. A máquina estava mais carregada que na medição de cima; o que vale é a comparação lado a lado |

| 07/12/2026 | Rust (`fundacao-2`, release), depois da etapa 2 da fundação, do Wuk e da Xargatha | 111,3 | 5.620 | 158.986 | Arien × Brogan, coleta desligada, máquina com a geração do bot (metade da vazão da linha de cima). Medidos alternados, 3 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`8fe7b8c`) 161,4 / 163,2 / 161,0; depois 157,8 / 159,0 / 159,7 (1,9% abaixo). `--diag`: aplicar uma decisão 3.605 → 3.630 ns (+0,7%), copiar o estado 1.141 → 1.149 ns, listar igual; heap do estado 4.283 → 4.386 bytes. A causa é tamanho: `ActiveEffect` 208 → 232 bytes (`finishing_steps`) e `Entity` com dono e imunidade. Compensação proposta: as 5 listas curtas de enum do `ActiveEffect` (restrições, deslocamentos, cores, tipos de lacaio) virarem conjuntos de bits |

| 07/12/2026 | Rust (`servidor-f1b`, release), depois do servidor mínimo (workspace, `session.rs`, `view.rs`, `visibility.rs`) | 207,8 | 10.494 | 296.858 | Arien × Brogan, coleta desligada. Medidos alternados, 3 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`2d82ceb`) 265,9 / 298,3 / 267,1; depois 296,7 / 301,2 / 296,9. Melhor passada: antes 306,9 / 309,2 / 304,5; depois 305,9 / 310,5 / 307,7. Iguais dentro do ruído (a máquina tinha carga de outras sessões, daí as medianas do "antes" baixas em duas rodadas). `--diag`: o `State` e as alocações são idênticos (616 bytes no lugar, 4.386 no heap em 34 blocos; 36 blocos e 6.609 bytes por decisão). O caminho quente não mudou: o código novo está fora dele e o servidor é outro pacote |
| 07/12/2026 | Rust (`fundacao-3`, release), listas de enum do `ActiveEffect` em conjunto de bits | 116,8 | 5.897 | 166.818 | a compensação da etapa 2: restrições, deslocamentos bloqueados, cores e tipos de lacaio em `EnumSet` (um `u16`; 5 `Vec` de 24 bytes a menos por efeito). Medidos alternados, 10 s, cpu 5, passada mediana em mil decisões/s: antes da etapa 2 (`8fe7b8c`) 160,7 / 162,6 / 165,0, depois 163,4 / 167,1 / 166,8; numa segunda série com a `main` da etapa 2 (`a2e4255`) junto: antes 162,4 / 177,3 / 162,2, main 159,7 / 159,9 / 159,6, depois 175,2 / 163,0 / 163,6. Alocação por decisão 6.609 → 6.542 bytes (antes da etapa 2: 6.562). Volta ao nível de antes da etapa 2 ou passa dele |
| 07/12/2026 | Rust (`fundacao-3`, release), depois da etapa 3 da fundação e da Garrus | 211,8 | 10.697 | 302.584 | máquina mais livre que na linha de cima (compare só dentro da série). Medidos alternados, 3 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes da etapa 2 (`8fe7b8c`) 295,4 / 302,0 / 300,1; `main` da etapa 2 (`a2e4255`) 175,7 (carga de fora) / 300,0 / 295,9; depois 293,2 / 302,6 / 304,7. `State` de 616 para 640 bytes no lugar (os 3 marcadores); alocação por decisão igual (6.542 bytes) |
| 07/12/2026 | Rust (`herois-lote-3-4`, release), depois do Mortimer, da Ignatia e da Whisper | 212,9 | 10.751 | 304.128 | Arien × Brogan, coleta desligada, máquina com a geração do bot (compare só dentro da série). Medidos alternados, 3 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`e682e17`) 295,1 / 297,1 / 299,3; depois 305,8 / 301,4 / 304,1 (as duas dentro do ruído, a de depois 2% acima). O que o motor ganhou: `Step::ForceDefenseCardMovement`, `PlaceTokenTrail`, `Filter::UnitOnSpawnPoint`, `count_empty_spawn_points`, campos de saída no `MoveUnit` e `origin_key` no `StraightLinePath`; só estes dois dependem da passada do Arien × Brogan, e custam um teste de `Option` |

| 07/12/2026 | Rust (`visao-f1a`, release), depois da visão por jogador (`view.rs`, `visibility.rs`, `upgrade_reveal` no `State`) | 212,3 | 10.723 | 303.321 | Arien × Brogan, coleta desligada, máquina com a geração do bot. Medidos alternados, 3 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`e682e17`) 291,3 / 291,9 / 293,8; depois 303,3 / 293,7 / 301,8. Melhor passada: antes 301,8 / 305,9 / 302,3; depois 313,0 / 313,7 / 314,5. Iguais dentro do ruído (a diferença é para o lado bom). `--diag`: `State` 640 → 648 bytes no lugar (o `upgrade_reveal`), 4.365 bytes em 34 blocos no heap (iguais), 35 blocos e 6.542 → 6.543 bytes por decisão, copiar o estado 1.075 → 967 ns, listar 2.730 → 2.751 ns, aplicar uma decisão 3.424 → 3.325 ns. O caminho quente não chama a visão |
| 08/12/2026 | Rust (`servidor-f4`, release), depois do desfazer (`Request::can_rollback`, `process_stack_anchored`, `rollback_owner`) | 212,0 | 10.704 | 302.773 | Arien × Brogan, coleta desligada, máquina com a geração do bot (compare só dentro da série). Medidos alternados, 6 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`3274043`) 307,2 / 180,7 (carga de fora) / 306,9 / 304,2 / 300,8 / 293,4; depois 285,4 (carga de fora) / 302,9 / 305,4 / 303,0 / 269,4 (carga de fora) / 301,3. Melhor passada: antes 315,6 / 312,8 / 316,7 / 316,2 / 315,4 / 312,5; depois 313,5 / 317,0 / 315,9 / 313,8 / 316,0 / 316,2. Iguais dentro do ruído. `--diag`: `State` e alocações idênticos (648 bytes no lugar, 4.365 no heap em 34 blocos; 34 blocos e 6.417 bytes por decisão): o desfazer não custa nada no caminho do treino porque `process_stack` é `run_stack::<false>` (a pergunta da marca sai na compilação) e a foto só existe na sessão do jogo ao vivo |

| 08/12/2026 | Rust (`herois-lote-5`, release), depois de Swift, Cutter e Silverarrow e das peças do lote 5 | 217,3 | 10.976 | 310.478 | Arien × Brogan, coleta desligada, máquina com a geração do bot. Medidos alternados, 3 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`3274043`) 304,7 / 306,7 / 302,4; depois 310,5 / 306,6 / 303,0 (iguais no ruído). Melhor passada: antes 315,9 / 314,8 / 315,4; depois 319,5 / 315,4 / 312,3. A primeira versão do motor novo media de 1% a 3% abaixo (série de 5 rodadas com a ordem trocada: 294,1 / 299,8 / 298,5 / 297,9 / 298,3 contra 296,4 / 305,0 / 303,7 / 301,0 / 307,2). Duas peças novas ficam no caminho quente (o `MoveSequence` de qualquer movimento e a derrota de lacaio) e a conta delas estava embutida nessas funções grandes; com a conta fora (`#[inline(never)]`, e só depois do teste `has_type`) a régua voltou ao nível da base (tirar cada uma das duas de propósito, numa série à parte, recuperava parte da diferença: 303,2 / 299,4 / 296,1 do motor novo contra 304,7 / 302,4 / 304,0 sem a aura e 303,5 / 309,1 / 310,6 sem o pagamento, base 306,9 / 306,1 / 303,4). `--diag`: `State` 648 bytes no lugar, 4.365 bytes em 34 blocos no heap, 34 blocos e 6.417 bytes por decisão, tudo igual à base. Os tempos de `--diag` variam de 5% a 10% de uma execução para outra: copiar o estado 1.036 / 1.099 ns na base contra 1.200 / 1.170 depois (nas quatro séries o "depois" saiu 8% a 10% acima, sem mudança de tamanho ou de blocos, e a passada inteira não mudou), listar 2.767 / 2.950 contra 2.792 / 3.093, aplicar uma decisão 3.408 / 3.609 contra 3.451 / 3.797. Causa da cópia mais lenta não achada (parece posição do código) |
| 08/12/2026 | Rust (`herois-lote-6`, release), depois de Takahide, Tigerclaw e Bain e das peças do lote 6 (F6) | 210,6 | 10.633 | 300.778 | Arien × Brogan, coleta desligada, máquina com a geração do bot (compare só dentro da série). Medidos alternados, 7 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`cefa688`) 300,6 / 303,4 / 302,4 / 297,1 / 292,9 / 305,5 / 303,4; depois 297,6 / 268,6 (carga de fora) / 298,5 / 302,9 / 295,8 / 300,8 / 302,2 (médias 300,8 e, sem a de carga de fora, 299,6: -0,4%, dentro do ruído). Melhor passada: antes 314,8 / 311,8 / 314,5 / 314,8 / 314,3 / 313,6 / 314,1; depois 312,3 / 313,7 / 310,7 / 313,0 / 311,9 / 309,2 / 311,7 (média 314,0 contra 311,8: -0,7%, que fica no que o `State` de 648 para 656 bytes e as peças novas explicam; a conta dos passos novos está fora do caminho quente, que são o menu e o movimento). A primeira versão do motor novo alocava mais por decisão (6.457 bytes contra 6.417 e `SelectStep` de 192 bytes, por três listas novas nele); com `EnumSet` para cor, ação e estado e `card_then` no lugar da lista de lugares, o `SelectStep` voltou a 128 bytes e a alocação aos números da base. `--diag` (3 execuções de cada, varia de 5% a 10%): `State` 648 → 656 bytes no lugar, 4.365 bytes em 34 blocos no heap (iguais), 34 blocos e 6.417 bytes por decisão (iguais); copiar o estado 1.042 / 1.158 / 1.065 ns na base contra 1.126 / 1.159 / 1.057 depois, aplicar uma decisão 3.434 / 3.823 / 3.530 contra 3.728 / 3.850 / 3.483 |
| 08/12/2026 | Rust (`herois-lote-7`, release), depois de Dodger, Widget e Mrak e das peças do lote 7 | 215,6 | 10.888 | 307.988 | Arien × Brogan, coleta desligada, máquina com a geração do bot (compare só dentro da série). Medidos alternados, 3 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`ef3c270`) 129,8 (carga de fora) / 295,5 / 304,2; depois 150,6 (carga de fora) / 307,0 / 308,0. Melhor passada: antes 152,6 / 311,8 / 314,9; depois 158,6 / 315,3 / 316,9. Iguais dentro do ruído (o depois fica 1% acima nas duas rodadas limpas). O que entrou no caminho quente: a janela de reação (`reaction_window`) e o `ForceDiscard` passaram a consultar as cartas-escudo (um `Vec` vazio quando ninguém tem o efeito) e o `SelectStep` ganhou um `bool` (`restrict_played_to_shields`), que coube no preenchimento. `--diag`: `State` 656 bytes no lugar, 4.365 bytes em 34 blocos (iguais), 34 blocos e 6.417 bytes por decisão (iguais); copiar o estado 1.937 → 1.940 ns, listar 5.309 → 5.143, aplicar uma decisão 6.524 → 6.308. Tamanhos (agora conferidos por `hot_path_types_keep_their_size` em `tests/pieces.rs`): `Step` 32, `Filter` 32, `Frame` 56, `SelectStep` 128, `State` 656; os passos grandes do Mrak (`PlaceTokensInLine`) vão em `Box` e o `PlaceTokenBatch` guarda só uma referência `'static` |

| 08/12/2026 | Rust (`servidor-f5`, release), depois do log, do reinício e do rewind (`engine/replay.rs`, `epoch` no `request_id`) | 210,2 | 10.616 | 300.284 | Arien × Brogan, coleta desligada, máquina com a geração do bot (compare só dentro da série). Medidos alternados, 3 rodadas de 10 s, cpu 5, passada mediana em mil decisões/s: antes (`cefa688`) 307,0 / 304,0 / 307,0; depois 301,0 / 305,3 / 306,1 (iguais no ruído). Melhor passada: antes 314,4 / 316,0 / 314,8; depois 310,0 / 315,4 / 312,7. `--diag` igual: `State` 648 bytes, 4.365 de heap em 34 blocos, 34 alocações e 6.417 bytes por decisão. O log não está no caminho do treino (não há sessão). |

| 08/12/2026 | Rust (`performance-1`, release), passada de desempenho: candidatos de casa a partir do filtro mais barato e `State` com blocos compartilhados entre as cópias | 501 | 25.300 | 716.155 | Arien × Brogan, coleta desligada, máquina com a geração do bot e carga de fora (`uptime` de 11 a 20 durante a medição). Medidos alternados, 12 rodadas de 8 s, cpu 5 a 100%, em mil decisões/s: mediana das passadas medianas, antes (`93304d0`) 306,9, depois 716,2 (2,33×); mediana das melhores passadas, antes 315,5, depois 741,5 (2,35×); pior passada mediana de todas as rodadas, antes 281,9, depois 699,9. Partidas/s e rodadas/s saem da razão com as decisões/s da mesma série. `--diag`: `State` de 656 para 552 bytes no lugar; no heap, de 4.365 bytes em 34 blocos para 479 em 4; aplicar uma decisão, de 34 blocos e 6.417 bytes para 20 e 3.307. Mesmos 28.570 casos e 20 de 20 partidas completas. A F4 não custava nada (ver "Passada de desempenho"). |

| 08/12/2026 | Rust (`herois-lote-7`, release), depois do merge da `performance-1` e da Trinkets (a Turret, o `PRE_ACTION_DISCARD`, o efeito preso à ficha) | 503,7 | 25.433 | 719.503 | Arien × Brogan, coleta desligada, máquina com a geração do bot (compare só dentro da série). Medidos alternados contra a `main` nova (`c0cc44e`): 3 rodadas de 10 s e 6 de 8 s, cpu 5, passada mediana em mil decisões/s, 9 rodadas: antes 726,0 / 708,0 / 723,1 / 709,9 / 724,3 / 727,1 / 722,6 / 713,5 / 715,4 (mediana 722,6), depois 717,6 / 708,9 / 712,1 / 705,3 / 719,5 / 723,0 / 720,6 / 720,5 / 720,5 (mediana 719,5): −0,4%. Melhor passada: antes mediana 747,1, depois 742,8 (−0,6%). Dentro do ruído (as rodadas variam ±1,5% entre si, e o depois ganhou em 3 das 9); o que o motor ganhou não passa pelo caminho quente (um braço a mais em `computed_stat`, em `board_candidates` e no `CountMatch`, `ActiveEffect` com mais dois `bool` no preenchimento, ainda 128 bytes). `--diag`: `State` 552 bytes, 479 bytes em 4 blocos por decisão, os mesmos 28.570 casos e 20 de 20 partidas, iguais à `main` nova. Tamanhos conferidos por `hot_path_types_keep_their_size` (`State` agora 552, `ActiveEffect` 128) |
| 08/12/2026 | Rust (`lote-7-compensa`, release), compensação do lote 7: `ResolvePreActionDiscard` sem `Box` e `lto = "fat"` no perfil release | 519,0 | 26.205 | 741.348 | Arien × Brogan, coleta desligada, máquina com a geração do bot (compare só dentro da série). Na medição do coordenador, a `main` com o lote 7 (`2dcd68e`) estava 2% abaixo da `c0cc44e` em todas as rodadas e o `--diag` tinha 1 bloco a mais por decisão (21 blocos, 3.317 bytes contra 20 e 3.307). **O bloco:** o `Step::ResolvePreActionDiscard(Box<PreActionDiscard>)` alocava uma caixa a cada ação primária (o defensor entra na cadeia de todo ataque e o herói em toda ação). Sem a caixa, com a lista de efeitos já tratados em `Option<Box<Vec<u16>>>` (o `Vec` direto engordava o `Step` de 32 para 40 bytes, e o `hot_path_types_keep_their_size` pegou), voltaram 20 blocos e 3.307 bytes. **Os 2%:** continuaram com o bloco fora (melhor passada 737,6 mil contra 751,9 mil da base), então não eram alocação. O `--diag` não mostra diferença (copiar 216/217 ns, listar 982/991, aplicar 1.345/1.354) e a divisão pré-merge (`ef3c270`) mostra que nenhum passo do lote 7 atrasa o motor antigo: a diferença aparece só com o motor rápido da `performance-1` (~27 ns por decisão) e é de posição e embutimento do código (as grandes funções de despacho absorvem o que o compilador passou a embutir). Cinco ensaios que não recuperaram nada, medidos alternados contra a base: `#[inline(never)]` nos resolvedores raros (`PlaceTokenBatch`, `PlaceTokensInLine`, `OfferRockUltimate`, `place_turret`, `remove_turret`, `gain_item`, `PreActionDiscard::resolve`, `RespawnMinionAtHex`) 731,6 mil de melhor passada; teste `has_type` antes da conta no `PreActionDiscard` e no escudo de descarte 728,1 mil; braços raros do `geometry::apply` (`FarthestEmptyAdjacent`, `MaxEmptySpacesInLine`) fora da função 730,3 mil; `reaction_window` com a forma da base e o escudo de descarte fora 728,1 mil; a varredura de `RepeatPrevention` fora de `can_repeat_action` (junto do primeiro). Todos ficaram até 1% abaixo do estado sem eles: a posição do código muda de um jeito que a conta não prevê. **O que recuperou:** LTO. Medidos alternados, 6 rodadas de 8 s, cpu 5, passada mediana em mil decisões/s: base (`c0cc44e`) 725,8 / 731,5 / 718,8 / 721,0 / 727,1 / 721,0 (mediana 723,4), depois 741,9 / 740,1 / 715,9 / 744,9 / 740,8 / 744,1 (mediana 741,3: +2,5%, ganhou em 5 das 6); melhor passada: antes 751,9 / 752,9 / 744,1 / 748,1 / 745,0 / 745,6 (mediana 746,8), depois 766,2 / 760,8 / 770,9 / 771,6 / 761,4 / 766,6 (mediana 766,4: +2,6%, ganhou em todas as 6). A mesma árvore sem LTO media 720,8 de mediana e 741,3 de melhor (−0,4% e −0,7% da base). LTO leve (`thin`) deu 729,7 / 754,4 (+0,8%) contra 740,4 / 765,7 do `fat` na mesma série. Custo: compilação limpa do servidor 32 s sem LTO, 34 s `thin`, 43 s `fat` (pico de memória do `rustc` igual, ~620 MB; o executável cai de 29,2 para 23,4 MB). `--diag`: `State` 552 bytes, 479 bytes em 4 blocos, 20 blocos e 3.307 bytes por decisão, os mesmos 28.570 casos e 20 de 20 partidas, iguais à `c0cc44e` |
| 08/12/2026 | Rust (`herois-lote-8`, release com `lto = "fat"`), depois do Ursafar e das peças dele (`CheckUnitOnBoard`, `SpendAdditionalLifeCounter`, `rules::has_unbound_fury` e `card_is_active`, `SelectStep::card_is_active`) | 518,6 | 26.190 | 740.900 | Arien × Brogan, coleta desligada, máquina com a geração do bot e carga de fora (`uptime` de 10 a 14; compare só dentro da série). Medidos alternados contra a `main` (`24fabe6`), cpu 5, 8 s por rodada, passada mediana em mil decisões/s: duas séries de 6 rodadas. Série 1 (com carga): antes 737,7 / 726,4 / 740,2 / 726,7 / 718,7 / 666,7, depois 738,3 / 716,7 / 742,7 / 703,0 / 667,0 / 693,9 (as rodadas 4 a 6 têm a cpu 5 partilhada, daí os números baixos dos dois lados). Série 2: antes 739,5 / 731,7 / 743,8 / 745,0 / 747,0 / 727,0 (mediana 741,6), depois 744,2 / 736,0 / 741,0 / 737,3 / 740,7 / 745,0 (mediana 740,9). Melhor passada, médias das 6: série 1 antes 765,1 e depois 760,1 (−0,7%); série 2 antes 765,5 e depois 766,8 (+0,2%). Iguais dentro do ruído. `--diag` (3 execuções de cada): `State` 552 bytes no lugar, 479 bytes em 4 blocos no heap, 20 blocos e 3.307 bytes por decisão, os mesmos 28.570 casos e 20 de 20 partidas, iguais à base; copiar o estado 220 / 235 / 215 ns na base contra 233 / 211 / 217, listar 978 / 963 / 982 contra 1.049 / 962 / 993, aplicar uma decisão 1.347 / 1.319 / 1.348 contra 1.414 / 1.312 / 1.355. O que o motor ganhou fica fora do caminho quente (passos novos de uso raro, e a conta de `card_is_active` só roda na seleção de carta com o filtro ligado). Tamanhos conferidos por `hot_path_types_keep_their_size` |

O contrato (eventos, textos, ordem das opções) não custa nada com a coleta desligada: +1% sobre a base com a mesma compilação, dentro do ruído. O que foi preciso para isso:
- **uma unidade de compilação** (`codegen-units = 1` no `Cargo.toml`). Com as 16 do padrão, a primeira versão do contrato media 5% abaixo da base, e nenhum corte no código novo mexia nesse número: as funções de `rules.rs`, que não tinham mudado, estavam compiladas de outro jeito (outro tamanho, outras funções embutidas). Com uma unidade a base ganha de 3% a 5% e essa diferença some;
- **o texto impresso das cartas fora do `CardDef`** (`data::card_print`): dentro dele, a régua caía de 1,5% a 2,5% (medido com uma unidade). A causa provável, não conferida, é a memória: os textos ficam entre os blocos que o motor lê o tempo todo;
- **a ordem do tabuleiro num número por entidade** (`Entity::rank`), e não numa lista no estado, que era um bloco a mais a copiar em cada ensaio (cerca de 2%, medido ainda com 16 unidades);
- sem medição própria, por forma: o pedido vai direto para o estado (`st.ask`), e não dentro do `StepResult` que todo passo devolve; os textos das opções e o contexto do pedido só são montados com a partida no ar (`Request::live`).

A passada de padrões não tinha a velocidade como alvo. O ganho veio de quatro trocas de forma:
- chave do contexto de um byte no lugar de texto (cerca de +4% sozinha; o contexto como array indexado pela chave foi medido e ficou ~4% atrás do vetor pequeno);
- o efeito de cada carta resolvido na criação da partida, em vez de uma busca por texto num dicionário a cada consulta;
- a resposta do jogador (`Sel`) copiável;
- as ações secundárias e as listas da seleção emprestadas em vez de copiadas.

### Passada de desempenho (`performance-1`, 08/12/2026)

A régua pedia pelo menos 1% sobre a `main` (`93304d0`); veio 2,33× na passada mediana (306,9 → 716,2 mil decisões/s) e 2,35× na melhor (315,5 → 741,5), sem mudar comportamento: o relatório de `cargo test --release --workspace` (incluindo `--test trace` com todas as fixtures e a visão por jogador) saiu igual, número por número, a cada mudança, e o `--diag` fechou os mesmos 28.570 casos e 20 de 20 partidas completas. Medição: binários alternados na cpu 5, 8 a 10 s por rodada, com a máquina carregada por outras sessões (`uptime` de 10 a 22); só valem as rodadas em que a cpu 5 ficou a 100%.

O perfil veio de ferramentas feitas para isto, fora do repositório (o `perf` continua sem sudo): um amostrador de `SIGPROF` com `backtrace` e `addr2line`, e um alocador contador que guarda o `backtrace` de cada alocação. O primeiro número enganou: o que se imaginava ser a cópia do `State` era uma parte pequena, e **cerca de metade do tempo estava na seleção de casas**, que varria o tabuleiro inteiro (540 a 806 casas) para achar candidatos e só depois filtrava. O `--diag` ganhou "heap por campo" (blocos, bytes e tempo de copiar cada campo do `State`), que é o que mostra qual campo vale a pena compartilhar.

O que ganhou, na ordem em que entrou (mil decisões/s, passada mediana / melhor, alternados contra o passo anterior):
- **candidatos de casa a partir do filtro mais barato** (`SelectStep` de casa): 303 / 317 → 495 / 513 (+63%). Os candidatos saem da lista do filtro mais curto (`Bound::tiles`: alcance do movimento, zonas seguras do viagem rápida, disco de alcance por `Board::tiles_within`) e não de todas as casas; a ordem das opções tem de ser a do Python, então a lista é ordenada por `Board::py_rank` (o inverso de `py_order`). `tests/board.rs` confere `py_rank` e `tiles_within` contra uma varredura, em todos os mapas;
- **`token_pool` em `Arc<[Vec<_>>]`** (não muda depois da criação): → 525 / 544 (+6%);
- **`active_aura_cards` como iterador**, sem `Vec` por chamada: → 580 / 598 (+10%);
- **viagem rápida**: as zonas com inimigo marcadas num conjunto de 256 bits numa só passada e `fast_travel_has_safe_zone` sem alocar: → 616 / ~640 (+6%);
- **ordenar os candidatos de casa por bits** (`[u64; 16]` por `py_rank`) no lugar de `sort`: → 637 / ~660 (+3%);
- **`minions`, `waves`, `battle_zones` e `last_turn_positions` em `Arc`**: 638 / 656 → 663 / 687 (+4%); copiar o estado de 631 para 481 ns;
- **`entities`, `pos` e `occupant` em `Arc`** (o `occupant` é um bloco de 2.288 bytes, fora do caminho rápido do `malloc`): 665 / 688 → 673 / 697 (+1,2%; melhor passada à frente em 7 de 8 rodadas). Quem escreve (`place`, `remove`, ficha posta) usa `Arc::make_mut`;
- **`heroes` em `CowList`** (um `Arc<[T]>` que lê por `Deref` e copia ao escrever por `DerefMut`): 678 / 700 → 708 / 730 (+4,5%). Tirou 6,5 blocos de cada cópia (a lista, a mão, o descarte, as jogadas e os itens de cada herói) e nenhuma linha de escrita mudou. O ensaio de uma opção quase nunca escreve num herói;
- **`check_passive_abilities` sem o `Vec` de cartas**: +1,5% a 3% (com a máquina muito carregada) e um bloco a menos por decisão.

Diagnósticos (`--diag`, média por ponto de decisão, antes e depois medidos em sequência com a mesma carga):

| | Antes (`93304d0`) | Depois (`performance-1`) |
|---|---|---|
| `State` no lugar | 656 bytes | 552 bytes |
| `State` no heap (média; máximo) | 4.365 bytes em 34 blocos; 6.803 | 479 bytes em 4 blocos; 2.913 |
| copiar o estado | 1,58 µs | 0,31 µs (0,21 com a máquina mais livre) |
| listar as opções | 4,48 µs | 1,47 µs |
| aplicar uma decisão até a próxima | 5,50 µs; 34 blocos, 6.417 bytes | 1,97 µs; 20 blocos, 3.307 bytes |

O `--diag` aplica cada decisão sobre uma cópia do estado, então a primeira escrita num herói (o `commit_card`) refaz o bloco compartilhado dos heróis nessa medida; na corrida da régua e no treino o estado é dono do bloco e a cópia não acontece. Na busca do bot, cada nó novo que escreve num herói paga essa cópia uma vez, no lugar de pagá-la em toda cópia do estado.

A F4 (desfazer) não custava nada na régua: `79a9f0e^` (`3274043`) contra `79a9f0e` (o commit que traz o desfazer), alternados, 8 rodadas de 8 s na cpu 5 (6 limpas, as outras 2 com carga de fora), passada mediana nas limpas 293,8 / 307,3 / 307,6 / 294,5 / 298,7 / 306,1 contra 309,0 / 301,3 / 270,2 / 309,5 / 311,7 / 308,2 (iguais no ruído) e melhor passada de 314,0 a 316,2 contra 318,2 a 320,4 (o depois um pouco à frente, por posição de código); o `State` e as alocações do `--diag` são idênticos (648 bytes, 34 blocos, 6.417 bytes por decisão). Não há o que compensar.

O que foi tentado e não ficou:
- `cards` em `CowList`: 3 blocos no heap por cópia em vez de 4, mas a régua ficou igual (com `cards` compartilhado 707,1 / 702,8 / 709,7 / 714,6; sem 710,9 / 716,6 / 714,2 / 706,8): o ensaio escreve o estado das cartas quase sempre, então a cópia só trocou de lugar. Voltou;
- vetores pequenos no lugar (mão, descarte, jogadas, itens) foram descartados antes de medir: precisariam de um tipo novo com `unsafe` ou de uma dependência, e o `CowList` já tirava os mesmos blocos sem nada disso.

Armadilhas desta passada:
- campo compartilhado que o ensaio escreve custa a cópia do bloco inteiro na primeira escrita: antes de pôr um campo novo em `Arc` ou `CowList`, olhe o "heap por campo" do `--diag` e meça;
- `entities`, `pos`, `occupant`, `waves`, `battle_zones`, `last_turn_positions`, `minions` e `token_pool` são `Arc` simples (escreva com `Arc::make_mut`); `heroes` é `CowList` (escreva como antes). `CowList` não tem `push`: monte um `Vec` e converta com `.into()`;
- o que sobrou por cópia (4 blocos): a pilha (`stack`), o contexto (`ctx`), o pedido (`request`) e as cartas (`cards`), que o ensaio escreve de verdade.

Lances idênticos: as respostas do `RandomAgent(seed)` da régua do Python são gravadas por `tools/regua/record_answers.py` (`tests/fixtures/regua/arien-brogan.jsonl.gz`), e o Rust as refaz. A preparação, fora do tempo medido, confere a cada decisão o tipo do pedido, o número de opções e se a resposta está entre elas. No fim confere vencedor, rodada e resumo final. As 20 batem.

Rodar (da raiz do repo):
```
PATH=$HOME/.cargo/bin:$PATH taskset -c 4-7,12-15 nice -n 19 cargo build --release --example regua
/usr/bin/time -v taskset -c 5 target/release/examples/regua --secs 30
taskset -c 5 target/release/examples/regua --secs 30 --events
taskset -c 5 target/release/examples/regua --diag
```

`--events` mede com a coleta de eventos ligada e os eventos levados a cada decisão, como no jogo ao vivo. Sem ela, a coleta fica desligada, como no treino.

Diagnósticos do Rust (07/12, `--diag`, média por ponto de decisão; antes e depois da passada de padrões, medidos em sequência):

| | Antes (`2e922b0`) | Depois (`b486ffa`) |
|---|---|---|
| copiar o estado | 1,24 µs | 1,18 µs |
| listar as opções | 3,96 µs | 3,04 µs |
| aplicar uma decisão até a próxima | 4,82 µs | 3,72 µs |
| alocações por decisão | 37 blocos, 8,6 KB | 36 blocos, 6,5 KB |
| `State` no heap (média; máximo) | 4,4 KB; 8,1 KB | 4,2 KB; 6,6 KB |

Memória de pico: 6 MB. O `State` tem 488 bytes no lugar, em 34 blocos no heap.

Com o contrato (`contrato-no-motor`, coleta desligada, contra a base com a mesma compilação): o `State` tem 616 bytes no lugar (o pedido em aberto guarda o texto) nos mesmos 34 blocos, 4,3 KB no heap; copiar o estado 1,03 µs (era 0,99), listar as opções 2,62 µs (2,58), aplicar uma decisão 3,23 µs (3,19), 36 blocos e 6,5 KB por decisão (iguais).

Gargalos anotados (sem otimizar ainda):
- listar as opções toma ~59% do tempo;
- o ensaio clona o estado inteiro para cada opção ensaiada, e cada decisão aloca quase o mesmo que uma cópia do `State`;
- quem pede o ensaio monta um `Frame` copiando o próprio passo, e o ensaio copia esse `Frame` de novo (`SelectStep` de número, `ResolveCard`, `MayRepeat`);
- os filtros sem preparo são copiados para dentro do `Bound` a cada seleção (`Bound::Apply`);
- o `State` é 34 blocos no heap: vetores pequenos de tamanho fixo por partida (mão, descarte, lacaios, fichas) poderiam ficar no lugar;
- não há perfil, porque o `perf` precisa de sudo neste PC.

O primeiro, o segundo, o quinto e o sexto itens foram atacados na "Passada de desempenho" acima; o perfil passou a existir (amostrador próprio, fora do repositório).

O autogroup do kernel divide a cpu entre sessões e ignora o `nice`, então a régua imprime também a taxa por tempo de cpu e a fatia de cpu que teve.

## Próximo

1. ~~Regravar as partidas dos outros heróis~~ (feito em 07/12): os 30 `<herói>-brogan` (2 sementes cada) e o da Razzle em `traces-pendentes/` estão em `tools/conferencia/regravar_fixtures.py` e regravados com eventos e pedidos; as decisões, os pontos de retomada e os estados ficaram idênticos aos das antigas.
2. **Servidor** com a mesma API REST e WebSocket do Python, para o frontend da main (contrato em `docs/pesquisa/contrato-frontend.md`). O jogo passa todo pelo WebSocket, com a visão inteira de cada jogador a cada mudança. Desfazer, rewind, log de replay e o resto do que é só do jogo ao vivo: liga/desliga por partida. Ele só oferece herói pronto (`effects::hero_is_ready`).
3. **Os outros 30 heróis do pool** (28 depois da Rowenna e da Misa). A Cordelia, que é beta (`is_playtest=True` no Python), fica de fora até sair oficialmente (decisão do Jonathan, 07/12/2026): o lote 2 passa a ser Sabina e Wasp. Pelo plano de `docs/pesquisa/catalogo-dos-herois.md` e na forma de "Como escrever uma carta":
   - a fundação primeiro, em 3 etapas feitas pelo arquiteto: (1) passos utilitários, filtros genéricos e ganchos de carta, **feita em 07/12** (ver "O que a etapa 1 da fundação entregou"), com a Rowenna e a Misa portadas como prova; (2) fichas no tabuleiro, efeito de fim de turno, lacaios e zonas, **feita em 07/12** (ver "O que a etapa 2 da fundação entregou"), com o Wuk e a Xargatha portados como prova; (3) ação aninhada, cartas na mesa, marcadores, deslocamento em dupla, **feita em 07/12** (ver "O que a etapa 3 da fundação entregou"), com a Garrus portada como prova; do F6 ficaram a troca de cartas, a cor e o baralho (fechados no lote 6);
   - depois 13 lotes de heróis para devs em paralelo; a etapa 1 libera os lotes 1, 2 e 13, a etapa 2 os 3, 4 e 12, a etapa 3 os 5 a 11;
   - cada herói já tem 2 partidas gravadas contra o Brogan em `tests/fixtures/traces/<herói>-brogan.jsonl.gz` (a da Razzle fica em `traces-pendentes/` até existir herói de várias peças). `tools/conferencia/catalogar_herois.py --hero Nome` dá a ficha do que falta.
   - essas partidas já trazem eventos e textos de pedido: o contrato de cada herói é conferido junto com as regras.
4. Compilar para o Raspberry Pi 4 (aarch64 Linux) e para o Mac (aarch64 macOS).
