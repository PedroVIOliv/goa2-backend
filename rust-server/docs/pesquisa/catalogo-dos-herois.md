# Catálogo dos heróis a portar

**Versão 2 · 07/12/2026** · a Cordelia (beta, `is_playtest=True`) sai do plano até ser lançada oficialmente (decisão do Jonathan): o lote 2 fica Sabina e Wasp. As tabelas abaixo ainda a contam.

**Versão 1 · 07/12/2026** · primeira versão: varredura por AST dos 34 arquivos `*_effects.py` da referência (`dc95744`), peças novas por herói, peças compartilhadas, mecânicas especiais e proposta de lotes. Gerado com `tools/conferencia/catalogar_herois.py`.

## Resumo

- **A portar:** 31 heróis com partida de verdade (30 do pool jogável + Cordelia, que é playtest) e 2 de teste (Rogue e Knight, fora dos lotes). Arien e Brogan já estão completos. Os 32 arquivos de efeito restantes (31 heróis + Rogue; Knight não tem arquivo) somam **566 efeitos**: dos 602 registrados (580 de carta e 22 magias da Gydion) saem os 36 de Arien e Brogan.
- **Peças novas:** 69 passos e 33 filtros que o Rust não tem e algum herói usa; **24 passos e 17 filtros são usados por 2 ou mais heróis**. Arien e Brogan exercitam 20 passos e 15 filtros.
- **O que mais se repete** (heróis do pool que usam): passos utilitários (`CountStep`, `ForEachStep`: 12 cada), filtros genéricos (`CardsInContainerFilter`: 11, `CountMatchFilter`: 10), fichas no tabuleiro (`PlaceTokenStep`: 10; 11 heróis ao todo), gancho `should_offer_passive` (10), efeito de fim de turno (`DELAYED_TRIGGER` ou `finishing_steps`: 9), ação aninhada `PerformPrimaryActionStep` (6).
- **Fichas:** 15 tipos, cada um usado por um herói só, mas toda a infraestrutura de ficha (colocar, tirar, mover, limpar no fim da rodada, nascer em cima) serve 11 heróis. É a maior peça compartilhada.
- **Tipos de efeito ativo:** dos 29, cinco estão conferidos (por partida ou por `tests/active.rs`), três têm consulta escrita e nunca exercitada, dezesseis param com `não portado` onde são consultados e cinco não têm consulta nenhuma no Rust (ver a seção 4.4).
- **Os que mexem no motor inteiro:** NebKher (topologia, ilusões, carta do slot anterior), Gydion (livro de magias), Razzle (várias peças: o `create_game` recusa), e em menor grau Emmitt (duas cartas, iniciativa invertida), Hanu (controle de ação) e Snorri (runas).
- **Proposta:** 13 lotes (seção 6) e uma fundação em 3 etapas. A fundação cabe em 3 etapas: a 1 libera os lotes 1, 2 e 13 (Razzle); a 2, os lotes 3, 4 e 12 (Gydion); a 3, os demais. Os três heróis grandes (Razzle, Gydion, NebKher) ficam escalonados pelo que cada um pede.
- **Partidas gravadas:** 31 heróis × 2 sementes (LONG, `forgotten_island`, contra Brogan), 4,0 MB comprimidos. Nenhum herói falhou na gravação. Razzle grava, mas o Rust não cria a partida: a fixture dele ficou em `tests/fixtures/traces-pendentes/` (seção 8).

## 1. Como foi feito

- **Varredura:** `tools/conferencia/catalogar_herois.py` (só `python3`, sem o venv da referência) lê com `ast` os 34 `*_effects.py`. Para cada efeito registrado (`@register_effect`, `@register_spell_effect`) segue a herança de classes do arquivo e as funções e classes auxiliares do módulo, e coleta: `*Step`, `*Filter`, membros de enum (`EffectType`, `TokenType`, `MarkerType`, `RuneType`, `PassiveTrigger`, ...), argumentos de cada passo e filtro, funções importadas de `goa2.engine.*`.
- **Corpo dos passos:** para cada passo e filtro a varredura registra também os membros de enum citados no corpo da classe (ex.: `ScheduleActionControlStep` cria `CONTROL_NEXT_ACTION` sem que o script do Hanu o cite). Isso entra como 'indireto'.
- **Ganchos, passivas, auras e 'duas cartas':** de `data/effects.json` (o que cada classe sobrescreve), cartas e ultimates de `data/heroes.json`.
- **'Já existe no Rust':** as variantes de `steps::Step` e `filters::Filter` (lidas de `src/steps.rs` e `src/filters.rs`) e a leitura dos pontos `not_ported!` de `src/`. Existir não quer dizer conferido: 'conferido' é o que Arien e Brogan exercitam nas 18 partidas gravadas. Um passo que existe pode não aceitar um argumento novo; a lista de argumentos não exercitados está em `--hero`.
- **Limites:** a varredura lê nomes. O que um passo faz por dentro (outros passos que ele empilha, `EffectManager`, `rules.py`) só aparece quando o corpo cita um enum. Números de peças são, portanto, piso. Tamanhos são **linhas físicas de Python**, não esforço em Rust.
- **Para um herói só:** `python3 tools/conferencia/catalogar_herois.py --ref $REF --hero Mortimer` imprime a ficha dele (peças que faltam, com quem divide cada uma, arquivo e linhas do Python, passos e filtros de cada carta).

## 2. O que o Rust já tem

- **Passos conferidos por partida** (Arien e Brogan usam nos efeitos): `AttackSequence`, `CheckAdjacency`, `CheckContextCondition`, `CheckHeroDefeatedThisRound`, `CountCards`, `CreateEffect`, `DiscardCard`, `ForceDiscard`, `ForceDiscardOrDefeat`, `GainCoins`, `MayRepeatOnce`, `MoveSequence`, `MoveUnit`, `PlaceUnit`, `PushUnit`, `RecordHex`, `RetrieveCard`, `Select` (alvos UNIT, UNIT_OR_TOKEN, HEX, CARD, NUMBER; cartas só de HAND e DISCARD), `SetContextFlag`, `SwapUnits`.
- **Passos que existem no Rust e nenhuma carta exercitou:** `DefeatUnit`, `RemoveUnit`, `SetActor` (o motor usa na defesa), `CheckPassiveAbilities` com qualquer gatilho (o motor dispara `before_action`, `before_attack`, `before_movement`, `before_skill`, `before_defense`, `after_attack`, `after_movement`, `after_basic_skill`, `after_basic_action`, `after_primary_action`, `after_resolve_card`, `after_card_discard`, `after_push`; faltam só `after_place_marker`, `after_laugh` e `before_prepare_spellbook`), `FlipTieBreakerCoin`, `FastTravelSequence`/`FastTravelUnit`, `CheckLanePush`.
- **Filtros conferidos:** `AdjacencyToContext`, `AdjacentSpawnPoint`, `CanBeMovedByActor`, `ExcludeIdentity`, `HasEmptyNeighbor`, `InStraightLine`, `LineBehindTarget`, `Obstacle`, `Or`, `PlayedCard`, `Range`, `SpawnPoint`, `StraightLinePath`, `Team`, `UnitType`, mais o `ChargeAnchor`. Existem sem uso em carta: `Immunity` (o `SelectStep` o aplica sozinho), `MovementPath` (usado por 21 heróis como filtro explícito), `FastTravelDestination`.
- **Ganchos de efeito:** só `build_steps`, `build_defense_steps` e `get_passive_steps` (com `get_passive_config`). `should_offer_passive`, `build_on_block_steps`, `get_stat_auras`, `get_movement_aura`, `get_action_prevention_reason`, `plays_two_cards` e `on_ultimate_unlocked` param com `não portado` quando o efeito os sobrescreve.
- **Fichas:** os 15 tipos existem no enum e no estoque (`EntityKind::Token(TokenType)`, 35 entidades criadas na partida), e as minas já deixam passar. Faltam os atributos da ficha (dono, atravessável, virada, persiste no fim da rodada, imune a ações inimigas) e todo o ciclo de vida: colocar, tirar, mover, limpar no fim da rodada (`end_phase.rs` para), nascer ou renascer em cima de uma ficha (idem).
- **Estado que o `State` ainda não tem** (fotos do Python com isso são puladas): marcadores (`state.markers`), `rune_slots`, `wish_cast_count`, peças de herói (`piece_supply`, `acting_piece_id`), `extra_turn_card`, `pending_second_cards`, `planning_done`, `turn_discard_log`, `card_guess`, `card_reveal`, `individual_winner_id`/`victory_condition`, e nas cartas `initiative_override`, `is_active`, `enraged_active_override`, `metadata`.

## 3. Panorama dos heróis

Grupo: **pool** (lista de heróis do servidor), **playtest** (Cordelia: fora da lista padrão, jogável), **teste** (Knight e Rogue). Estrelas são a dificuldade do `HERO_DIFFICULTY_STARS`. 'Peças novas' são passos e filtros que o Rust não tem; 'excl.' é quantas só esse herói usa e quantas linhas de Python elas somam. 'Mecânicas próprias' é a contagem manual de coisas de motor que só ele pede (tipo de efeito que o Rust ainda não lê, estado novo, gancho, entidade nova); **tamanho** = (linhas de efeitos + linhas Python das peças exclusivas + 150 × mecânicas próprias) ÷ 558 (as linhas do `arien_effects.py`), então Arien = 1,0. É uma régua de comparação, não horas.

| Herói | Grupo | ★ | Efeitos | Linhas | Passos novos | Filtros novos | Excl. (peças / linhas) | Mecânicas próprias | Tamanho |
|---|---|---|---|---|---|---|---|---|---|
| Rogue | teste | - | 3 | 76 | 2 | 0 | 0 / 0 | 1 | 0,4 |
| Garrus | pool | 2 | 18 | 498 | 3 | 1 | 0 / 0 | 0 | 0,9 |
| Sabina | pool | 1 | 18 | 552 | 4 | 1 | 0 / 0 | 0 | 1,0 |
| Widget | pool | 3 | 18 | 572 | 5 | 2 | 0 / 0 | 0 | 1,0 |
| Swift | pool | 3 | 18 | 494 | 3 | 2 | 0 / 0 | 1 | 1,2 |
| Misa | pool | 2 | 18 | 511 | 1 | 3 | 0 / 0 | 1 | 1,2 |
| Silverarrow | pool | 2 | 18 | 520 | 2 | 1 | 1 / 55 | 1 | 1,3 |
| Brynn | pool | 3 | 17 | 544 | 2 | 2 | 1 / 57 | 1 | 1,3 |
| Wasp | pool | 1 | 18 | 624 | 5 | 2 | 0 / 0 | 1 | 1,4 |
| Xargatha | pool | 1 | 18 | 585 | 2 | 1 | 1 / 49 | 1 | 1,4 |
| Cutter | pool | 3 | 18 | 506 | 5 | 3 | 3 / 131 | 1 | 1,4 |
| Wuk | pool | 3 | 18 | 647 | 5 | 4 | 0 / 0 | 1 | 1,4 |
| Rowenna | pool | 2 | 18 | 765 | 2 | 2 | 0 / 0 | 1 | 1,6 |
| Ignatia | pool | 4 | 17 | 693 | 3 | 5 | 1 / 75 | 1 | 1,6 |
| Mortimer | pool | 3 | 18 | 958 | 5 | 3 | 0 / 0 | 0 | 1,7 |
| Mrak | pool | 3 | 17 | 402 | 4 | 6 | 4 / 300 | 2 | 1,8 |
| Whisper | pool | 2 | 18 | 680 | 4 | 4 | 2 / 197 | 1 | 1,8 |
| Takahide | pool | 4 | 20 | 488 | 3 | 2 | 1 / 119 | 3 | 1,9 |
| Tali | pool | 3 | 18 | 627 | 7 | 1 | 1 / 136 | 2 | 1,9 |
| Hanu | pool | 3 | 18 | 380 | 5 | 4 | 3 / 241 | 3 | 1,9 |
| Dodger | pool | 1 | 18 | 603 | 4 | 3 | 1 / 32 | 3 | 1,9 |
| Tigerclaw | pool | 1 | 18 | 820 | 4 | 2 | 3 / 115 | 1 | 1,9 |
| Emmitt | pool | 4 | 18 | 584 | 6 | 7 | 4 / 95 | 3 | 2,0 |
| Bain | pool | 2 | 18 | 560 | 6 | 3 | 5 / 273 | 2 | 2,0 |
| Ursafar | pool | 2 | 18 | 640 | 8 | 1 | 2 / 85 | 3 | 2,1 |
| Trinkets | pool | 3 | 18 | 523 | 9 | 0 | 2 / 86 | 4 | 2,2 |
| Cordelia | playtest | 2 | 18 | 655 | 4 | 2 | 2 / 109 | 3 | 2,2 |
| Min | pool | 2 | 18 | 699 | 7 | 1 | 2 / 125 | 4 | 2,6 |
| Razzle | pool | 4 | 18 | 535 | 6 | 3 | 6 / 480 | 3 | 2,6 |
| Snorri | pool | 4 | 18 | 765 | 8 | 2 | 5 / 268 | 3 | 2,7 |
| Gydion | pool | 4 | 24 (22 magias) | 807 | 9 | 7 | 6 / 351 | 4 | 3,2 |
| NebKher | pool | 4 | 18 | 723 | 8 | 5 | 5 / 407 | 6 | 3,6 |

Linhas = código dos efeitos sem comentários e docstrings. Knight não tem arquivo de efeitos (3 cartas, ids `knight_*` sem efeito registrado), por isso não aparece.

## 4. Peças novas usadas por 2 ou mais heróis (o arquiteto faz antes)

Contam só heróis com partida de verdade (os 31 acima); Rogue entra nos números entre parênteses quando muda algo. São as peças que os devs duplicariam se cada um fizesse a sua.

### 4.1 Os grupos de fundação

| Grupo | Conteúdo | Heróis | Linhas Py | Notas e onde o Rust para hoje |
|---|---|---|---|---|
| **F1** | Passos utilitários: contar, repetir para cada, escolher vários, coletar | 28: Garrus, Sabina, Swift, Misa, Silverarrow, Brynn, Wasp, Xargatha, Cutter, Wuk, Rowenna, Ignatia, Mortimer, Whisper, Tali, Hanu, Tigerclaw, Dodger, Emmitt, Bain, Ursafar, Trinkets, Cordelia, Min, Razzle, Snorri, Gydion, NebKher | 696 | Passos pequenos e genéricos. O Rust tem `CountCards`, `CheckContextCondition`, `RecordHex`, `SetContextFlag` e `MayRepeatOnce` (a struct `MayRepeat` já tem `max_repeats`). `ForEachStep` e `MultiSelectStep` são os de peso: percorrem uma lista do contexto e escolhem vários. |
| **F2** | Filtros genéricos | 26: Garrus, Sabina, Swift, Misa, Silverarrow, Brynn, Wasp, Cutter, Wuk, Rowenna, Ignatia, Mortimer, Mrak, Whisper, Takahide, Tali, Hanu, Dodger, Emmitt, Bain, Ursafar, Cordelia, Razzle, Snorri, Gydion, NebKher | 612 | Filtros. O Rust só tem `Or` e o caso especial `ChargeAnchor` da família `CountMatch`; `And`, `CountMatch` geral e `CardsInContainer` (que olha mão, descarte, jogadas, baralho) faltam e são os mais usados. |
| **F3** | Fichas no tabuleiro | 11: Widget, Wuk, Ignatia, Mortimer, Mrak, Tali, Emmitt, Trinkets, Min, Gydion, NebKher | 470 | Fichas no tabuleiro: colocar (`PlaceTokenStep` com `existing_token_key`, `hex_key`, `output_key`), tirar, mover (a ficha pode empurrar), colocar em lote com espaçamento, `TokenTypeFilter`, atributos da ficha, limpeza no fim da rodada, nascer e renascer sobre ficha, foto (`snapshot`) de ficha no tabuleiro, `TargetType` de ficha. Onde o Rust para hoje: `end_phase.rs` (limpar fichas; nascer e renascer sobre ficha), `card_steps.rs` (`clear` com ficha ao lado). |
| **F4** | Ação aninhada (executar a ação primária de outra carta) | 6: Garrus, Widget, Swift, Cutter, Tali, Ursafar | 217 | Ação aninhada: executar a ação primária de outra carta no meio de uma ação (`PerformPrimaryActionStep`), com o aborto e a restauração do contexto. Onde o Rust para hoje: `engine.rs` ('abortar com ação aninhada', 'abortar com pilha de contextos de ação'). NebKher usa a variante `PerformCardActionStep`. |
| **F5** | Efeito com gatilho no fim do turno (`DELAYED_TRIGGER`) | 9: Swift, Silverarrow, Xargatha, Tali, Hanu, Emmitt, Bain, Min, NebKher | - | Efeito com gatilho no fim do turno: `DELAYED_TRIGGER` e `CreateEffectStep.finishing_steps` (passos que rodam quando o efeito expira, `FinishedExpiringEffectStep`). O Rust não tem consulta nenhuma e `collect_turn_expiry` diz que nenhum efeito portado tem `finishing_steps`. Inclui os campos novos do `CreateEffectStep` (4.6). |
| **F6** | Cartas: jogadas/baralho, trocar, nomear cor | 10: Garrus, Widget, Takahide, Tali, Tigerclaw, Emmitt, Ursafar, Min, Snorri, NebKher | 170 | Cartas fora da mão e do descarte: o `SelectStep` de carta só aceita HAND e DISCARD (`not_ported` para PLAYED e DECK), mais `SwapCardStep`, `ForceDiscardByColorStep`, `ChooseCardColorStep`, `DiscardCardStep(source=PLAYED)`, estados de carta no filtro. |
| **F7** | Ganchos do efeito de carta | 14: Garrus, Sabina, Widget, Swift, Wasp, Xargatha, Cutter, Tali, Tigerclaw, Trinkets, Cordelia, Min, Snorri, Gydion | - | Ganchos do efeito de carta: `should_offer_passive` (10 heróis), `build_on_block_steps` (3), `get_stat_auras` (3), `get_movement_aura` (1), `get_passive_configs` (1), `get_action_prevention_reason` (1). Hoje cada um para com `não portado` em `effects/mod.rs`, `combat.rs` ou `steps.rs`. |
| **F8** | Marcadores | 2: Tigerclaw, Bain | 130 | Marcadores: `PlaceMarkerStep`, `RemoveMarkerStep`, `HasMarkerFilter`, `state.markers` (singleton, sai no fim da rodada e se o portador é derrotado), os efeitos nas estatísticas (`rules.rs`, item 4 'Marcadores' hoje vazio), o gatilho `after_place_marker`. Bain e Tigerclaw (e Rogue, de teste). |
| **F9** | Lacaios e zonas | 4: Xargatha, Whisper, Dodger, Gydion | 383 | Lacaios e zonas: `RespawnMinionAtHexStep`, `BattleZoneFilter`, `SpawnPointTeamFilter`, `MinionTypesFilter`. |
| **F10** | Efeitos com consulta pronta e sem conferência | 10: Misa, Whisper, Tali, Hanu, Dodger, Emmitt, Trinkets, Cordelia, Min, Snorri | - | Criação de efeitos cuja consulta já está escrita no Rust mas nenhuma partida exercitou: `AREA_STAT_MODIFIER` (`rules.rs`), `IMMUNITY_ENEMY_ACTIONS` (`combat.rs`), `DOUBLE_ITEMS` (`rules.rs`). Pede um teste de conferência (gravar uma partida em que o efeito aparece), não código novo. |
| **F11** | Deslocamento em dupla | 2: Widget, Hanu | 205 | Deslocamento em dupla: `CoDirectionalDragStep` e `CoMoverValidHexFilter`. Hanu e Widget. |

### 4.2 Passos que o Rust não tem e 2+ heróis usam

| Passo | Heróis | Python (arquivo:linha, linhas) | Grupo |
|---|---|---|---|
| `CountStep` | 12: Brynn, Garrus, Ignatia, Min, Mortimer, Razzle, Rowenna, Sabina, Snorri, Tigerclaw, Whisper, Xargatha | `utility.py:687` (64) | F1 |
| `ForEachStep` | 12: Cordelia, Dodger, Emmitt, Min, NebKher, Sabina, Swift, Trinkets, Ursafar, Wasp, Whisper, Wuk | `utility.py:967` (46) | F1 |
| `PlaceTokenStep` | 10: Gydion, Ignatia, Min, Mortimer, Mrak, NebKher, Tali, Trinkets, Widget, Wuk | `markers.py:115` (131) | F3 |
| `MultiSelectStep` | 8: Dodger, Min, Sabina, Swift, Trinkets, Ursafar, Wasp, Whisper | `selection.py:469` (171) | F1 |
| `MayRepeatNTimesStep` | 6: Garrus, Sabina, Tali, Trinkets, Wasp, Wuk | `utility.py:342` (92) | F1 |
| `PerformPrimaryActionStep` | 6: Cutter, Garrus, Swift, Tali, Ursafar, Widget | `cards.py:1767` (217) | F4 |
| `RemoveTokenStep` | 6: Emmitt, Gydion, Min, Mortimer, Widget, Wuk | `markers.py:81` (32) | F3 |
| `CheckUnitTypeStep` | 5: Rowenna, Silverarrow, Snorri, Ursafar, Wasp | `utility.py:613` (39) | F1 |
| `CollectUnitsStep` | 4: Cordelia, Emmitt, NebKher, Wuk | `utility.py:753` (50) | F1 |
| `ForceDiscardByColorStep` | 4: NebKher, Snorri, Takahide, Tali | `cards.py:502` (54) | F6 |
| `CheckUnitFiltersStep` | 3: Brynn, Gydion, Trinkets | `utility.py:856` (28) | F1 |
| `ComputeHexStep` | 3: Bain, Cutter, Tigerclaw | `utility.py:906` (59) | F1 |
| `SwapCardStep` | 3: Emmitt, Snorri, Takahide (+Rogue) | `cards.py:931` (73) | F6 |
| `AddContextValueStep` | 2: Mortimer, Razzle | `utility.py:94` (16) | F1 |
| `CheckDistanceStep` | 2: Misa, Trinkets | `utility.py:229` (54) | F1 |
| `CheckTargetDefeatedStep` | 2: Hanu, Ursafar | `combat.py:428` (27) | F1 |
| `ChooseCardColorStep` | 2: NebKher, Tali | `selection.py:1040` (43) | F6 |
| `CoDirectionalDragStep` | 2: Hanu, Widget | `movement.py:1403` (87) | F11 |
| `CombineBooleanContextStep` | 2: Ursafar, Wasp | `utility.py:654` (31) | F1 |
| `MoveTokenStep` | 2: Mortimer, Widget | `markers.py:877` (69) | F3 |
| `PlaceMarkerStep` | 2: Bain, Tigerclaw (+Rogue) | `markers.py:948` (82) | F8 |
| `PlaceTokenBatchStep` | 2: Emmitt, Mrak | `markers.py:288` (229) | F3 |
| `RecordTargetStep` | 2: Tali, Trinkets | `utility.py:141` (19) | F1 |
| `RespawnMinionAtHexStep` | 2: Dodger, Gydion | `combat.py:1197` (291) | F9 |

### 4.3 Filtros que o Rust não tem e 2+ heróis usam

| Filtro | Heróis | Python (arquivo:linha, linhas) | Grupo |
|---|---|---|---|
| `CardsInContainerFilter` | 11: Bain, Cordelia, Dodger, Emmitt, Gydion, NebKher, Rowenna, Takahide, Tali, Whisper, Wuk | `filters_cards.py:79` (38) | F2 |
| `CountMatchFilter` | 10: Cutter, Gydion, Ignatia, Misa, Mortimer, Mrak, NebKher, Razzle, Silverarrow, Wuk | `filters_composite.py:56` (80) | F2 |
| `TokenTypeFilter` | 8: Emmitt, Ignatia, Min, Mortimer, Mrak, NebKher, Widget, Wuk | `filters_units.py:149` (9) | F3 |
| `AndFilter` | 7: Brynn, Gydion, Hanu, Ignatia, Mortimer, Snorri, Whisper | `filters_composite.py:37` (17) | F2 |
| `AdjacencyFilter` | 5: Cordelia, Hanu, Rowenna, Sabina, Ursafar | `filters_units.py:180` (75) | F2 |
| `BattleZoneFilter` | 3: Dodger, Gydion, Whisper | `filters_hex.py:587` (24) | F9 |
| `HasUnresolvedCardFilter` | 3: Emmitt, Hanu, Takahide | `filters_cards.py:21` (14) | F2 |
| `NotInStraightLineFilter` | 3: Ignatia, Swift, Wasp | `filters_geometry.py:90` (46) | F2 |
| `RelativeDistanceFilter` | 3: Garrus, Misa, Wasp | `filters_geometry.py:532` (54) | F2 |
| `AdjacentToTerrainFilter` | 2: Mrak, Swift | `filters_hex.py:287` (43) | F2 |
| `BetweenHexesFilter` | 2: Misa, Wuk | `filters_geometry.py:792` (52) | F2 |
| `ClearLineOfSightFilter` | 2: Bain, Cutter | `filters_geometry.py:588` (82) | F2 |
| `CoMoverValidHexFilter` | 2: Hanu, Widget | `filters_geometry.py:672` (118) | F11 |
| `HasStraightLineDestinationFilter` | 2: Emmitt, Ignatia | `filters_geometry.py:249` (52) | F2 |
| `MinionTypesFilter` | 2: Gydion, Xargatha | `filters_units.py:160` (18) | F9 |
| `SameDirectionFromOriginFilter` | 2: Cutter, Mrak | `filters_geometry.py:367` (59) | F2 |
| `SpawnPointTeamFilter` | 2: Dodger, Gydion | `filters_hex.py:613` (50) | F9 |

### 4.4 Tipos de efeito ativo

Estado no Rust: **conferido** (um herói portado cria e a conferência passa por ele: partida gravada ou `tests/active.rs`), **consulta pronta** (lida no Rust, nenhuma carta portada o cria), **para** (o Rust consulta e interrompe com `não portado`; o ponto está na coluna), **sem consulta** (existe no enum, nada o lê: um herói portado criaria o efeito e ele seria ignorado em silêncio). Heróis: quem cria o tipo, direto ou por um passo do motor.

| Tipo | Estado no Rust | Onde o Rust para | Consulta no Python | Heróis |
|---|---|---|---|---|
| `DELAYED_TRIGGER` | sem consulta | - | cards.py, effects.py | 8: Bain, Emmitt, Hanu, Min, Silverarrow, Swift, Tali, Xargatha |
| `AREA_STAT_MODIFIER` | consulta pronta | - | stats.py | 5: Cordelia, Dodger, Misa, Tali, Trinkets |
| `IMMUNITY_ENEMY_ACTIONS` | consulta pronta | - | effects.py, rules.py | 4: Emmitt, Hanu, Snorri, Whisper |
| `ATTACK_IMMUNITY` | conferido | - | filters_units.py, rules.py | 2: Gydion, Tigerclaw |
| `MOVEMENT_ZONE` | conferido | - | movement.py, validation_movement.py | 2: Garrus, Silverarrow |
| `AFTER_CARDS_PLAYED_TRIGGER` | para | `phases.rs` (gatilhos na resolução) | effect_manager.py, phases.py | 1: NebKher |
| `BASIC_ACTION_STAT_BONUS` | para | `rules.rs` (`computed_stat`, precisa de `performing_card`) | stats.py | 1: Cordelia |
| `CONTROL_NEXT_ACTION` | para | `engine.rs` (controle de ação) | effects.py, handler.py | 1: Hanu |
| `DISCARD_SHIELD` | para | `card_steps.rs` (`ForceDiscard`), `combat.rs` (reação) | effects.py | 1: Mrak |
| `DOUBLE_ITEMS` | consulta pronta | - | stats.py | 1: Min |
| `EMPTY_HEX_OBSTACLE` | para | `rules.rs` (`is_obstacle_for_actor`) | validation_terrain.py | 1: Takahide |
| `ENRAGED` | sem consulta | - | dentro do script do herói | 1: Ursafar |
| `EQUILIBRIUM` | sem consulta | - | dentro do script do herói | 1: Ignatia |
| `ILLUSION_MINION_EQUIVALENCE` | sem consulta | - | rules.py | 1: NebKher |
| `LOS_BLOCKER` | para | `steps.rs` (`can_be_targeted`) | validation_targeting.py | 1: Min |
| `MINION_BATTLE_EXCLUSION` | para | `end_phase.rs` (`MinionBattle`) | combat.py | 1: Wuk |
| `MINION_DEFEAT_BOUNTY` | para | `combat.rs` (derrota de lacaio, 2 pontos) | effect_manager.py | 1: Swift |
| `MINION_PROTECTION` | conferido | - | combat.py | 1: Tali |
| `MOVEMENT_AURA_ZONE` | para | `steps.rs` (`MoveSequence`) | movement.py (`get_active_aura_effects`) | 1: Silverarrow |
| `PETRIFY` | sem consulta | - | validation_terrain.py | 1: Xargatha |
| `PLACEMENT_PREVENTION` | conferido | - | validation_displacement.py | 1: Wasp |
| `PRE_ACTION_DISCARD` | para | `steps.rs` (`ResolvePreActionDiscard`) | cards.py | 1: Trinkets |
| `PRE_ACTION_MOVEMENT` | para | `steps.rs` (`ResolvePreActionMovement`) | movement.py | 1: Misa |
| `REPEAT_PREVENTION` | para | `card_steps.rs` (`MayRepeat`) | validation_actions.py | 1: Dodger |
| `REVERSED_INITIATIVE` | para | `phases.rs` (ordem de iniciativa) | phases.py | 1: Emmitt |
| `STATIC_BARRIER` | para | `rules.rs` (`is_obstacle_for_actor`) | effect_manager.py, validation_terrain.py | 1: Wasp |
| `TOPOLOGY_ISOLATION` | para | idem TOPOLOGY_SPLIT | topology.py | 1: NebKher |
| `TOPOLOGY_SPLIT` | para | 9 pontos: `rules.rs`, `filters.rs`, `card_steps.rs`, `active.rs`, `end_phase.rs` | topology.py | 1: NebKher |
| `TARGET_PREVENTION` | conferido | - | - | nenhum a portar (só Arien) |

Só `DELAYED_TRIGGER` (8 heróis), `AREA_STAT_MODIFIER` (5) e `IMMUNITY_ENEMY_ACTIONS` (4) são criados por 2 ou mais heróis a portar; os demais tipos são de um herói só. Os três do Hanu (`CONTROL_NEXT_ACTION`, `DELAYED_TRIGGER`, `IMMUNITY_ENEMY_ACTIONS`) vêm de passos do motor (`ScheduleActionControlStep`, `ScheduleJourneyReturnStep`, `SetCardInitiativeStep`), não do script dele. `TARGET_PREVENTION` é só de Arien. Fichas e marcadores estão na seção 5.

### 4.5 Ganchos e gatilhos de passiva

| Gancho | Efeitos | Heróis (efeitos) | Estado no Rust |
|---|---|---|---|
| `should_offer_passive` | 10 | 10: Cordelia, Cutter, Garrus, Gydion, Min, Snorri, Swift, Tali, Tigerclaw, Widget | para (`steps.rs`) |
| `get_stat_auras` | 3 | 3: Sabina, Trinkets, Xargatha | para (`effects/mod.rs`) |
| `build_on_block_steps` | 9 | 3: Snorri (3), Tigerclaw (4), Wasp (2) | para (`combat.rs`) |
| `get_action_prevention_reason` | 1 | 1: Cordelia | para (`effects/mod.rs`) |
| `get_passive_configs` | 1 | 1: Snorri | existe (dado) |
| `get_movement_aura` | 1 | 1: Xargatha | para (`steps.rs`) |

Também por herói: `plays_two_cards` (Emmitt, a ultimate) e `on_ultimate_unlocked` (Takahide e Ursafar), ambos param no Rust (`phases.rs`, `end_phase.rs`). Os efeitos que só sobrescrevem `build_steps`, `build_defense_steps` e `get_passive_steps` já têm lugar no Rust.

Gatilhos de passiva usados pelos heróis a portar (todos disparados pelo motor do Rust, exceto os três marcados):

| Gatilho | Heróis |
|---|---|
| `after_attack` | 2: Min, Tali |
| `after_basic_action` | 2: Swift, Tigerclaw |
| `after_card_discard` | 2: Cordelia, Garrus |
| `before_action` | 2: Silverarrow, Snorri |
| `after_basic_skill` | 1: Wasp |
| `after_laugh` (o Rust não dispara) | 1: NebKher |
| `after_movement` | 1: Widget |
| `after_place_marker` (o Rust não dispara) | 1: Bain |
| `after_primary_action` | 1: Cutter |
| `after_push` | 1: Sabina |
| `after_resolve_card` | 1: Wuk |
| `before_defense` | 1: Snorri |
| `before_prepare_spellbook` (o Rust não dispara) | 1: Gydion |

### 4.6 Campos novos do `CreateEffectStep` e estado novo

Argumentos do `CreateEffectStep` que Arien e Brogan não usam. Os campos marcados com `*` ainda não existem no `ActiveEffect` do Rust (o gravador os lista como não modelados e pula a foto): `token_id`, `subject_id`, `granted_passive_effect_id`, `passive_uses_this_turn`, `marker_type`, `split_axis`, `split_value`, `isolated_hex`, `named_color`, `barrier_radius`, `barrier_origin_id`, `sacrifice_origin_token`, `discard_or_defeat`, `finishing_steps`, `grants_pass_through_obstacles`, `controlled_card_id`.

| Argumento | Heróis |
|---|---|
| `finishing_steps`* | 8: Bain, Emmitt, Min, NebKher, Silverarrow, Swift, Tali, Xargatha |
| `stat_value` | 5: Cordelia, Dodger, Misa, Tali, Trinkets |
| `is_token_effect` | 3: Min, Tali, Trinkets |
| `origin_id_key` | 3: Min, Tali, Trinkets |
| `apply_stat_value_only_if_result_at_least` | 1: Cordelia |
| `barrier_origin_id`* | 1: Wasp |
| `barrier_radius`* | 1: Wasp |
| `basic_attacks_only` | 1: Gydion |
| `discard_or_defeat`* | 1: Trinkets |
| `granted_passive_effect_id`* | 1: Cordelia |
| `grants_pass_through_obstacles`* | 1: Silverarrow |
| `isolated_hex`* | 1: NebKher |
| `named_color_key`* | 1: NebKher |
| `non_basic_attacks_only` | 1: Gydion |
| `protected_minion_types` | 1: Tali |
| `sacrifice_origin_token`* | 1: Tali |
| `source_card_id` | 1: Gydion |
| `split_axis`* | 1: NebKher |
| `split_value`* | 1: NebKher |
| `use_context_card` | 1: Gydion |

Estado novo no jogo (nada disto existe hoje no `State` do Rust):

| Estado | Heróis | Onde no Python |
|---|---|---|
| Marcadores (`state.markers`; Bounty, Poison, Venom) | Bain, Tigerclaw (e Rogue) | `domain/models/marker.py`, `steps/markers.py` |
| Runas (`hero.rune_slots`) | Snorri | `steps/markers.py:1067` |
| Livro de magias, `wish_cast_count` | Gydion | `steps/spells.py` |
| Peças do herói (`piece_supply`, `acting_piece_id`, `misc_entities`) | Razzle | `engine/hero_pieces.py`, `steps/pieces.py` |
| Torreta (entidade no tabuleiro) | Trinkets | `steps/markers.py:787`, `domain/models/token.py` |
| Duas cartas no turno (`pending_second_cards`, `planning_done`, `extra_turn_card`) | Emmitt | `engine/phases.py`, `engine/session.py` |
| `turn_discard_log` | Emmitt | `steps/cards.py` |
| `card_guess`, `card_reveal` (e a visão por jogador) | Bain, Cordelia | `steps/selection.py`, `steps/cards.py` |
| `individual_winner_id`, `victory_condition` | Cutter | `steps/cards.py:1644`, `steps/combat.py` |
| Na carta: `initiative_override` | Hanu | `steps/cards.py:90` |
| Na carta: `is_active`, `enraged_active_override`, `metadata` | Ursafar (e foto de Takahide) | `domain/models/card.py` |
| Atributos da ficha (dono, atravessável, virada, persiste, imune) | 11 heróis de fichas | `domain/models/token.py` |

## 5. Mecânicas especiais, por tema

Cada item diz quem usa e o que o Rust já tem ou onde para.

- **Ilusões** (NebKher): Ficha Illusion que conta como lacaio amigo para quem age (`ILLUSION_MINION_EQUIVALENCE`, `rules.py:636`; também `filters_units.py`, `stats.py`, `selection.py`). O Rust tem `is_illusion` e para em `TeamFilter`, `UnitTypeFilter`, `SelectStep` e `minion_defense_modifier` quando há ilusão no tabuleiro.
- **Minas** (Min): `MINE_BLAST` e `MINE_DUD` colocadas viradas, atravessáveis por todos; ao mover por cima, a mina sai e a bomba faz descartar (`TriggerMineStep`, `MinePathChoiceStep`). O Rust já trata mina como atravessável (`is_passable_token`) e já embaralha os tipos na criação, mas para em `MoveUnit`/`PushUnit` quando há mina no tabuleiro.
- **Divisão do tabuleiro** (NebKher; Emmitt, Cordelia e Razzle só chamam o serviço): Crack in Reality e Shift Reality. `TopologyService` (`engine/topology.py`) corta o tabuleiro por uma linha e isola a conjurante. O Rust tem `topology_active` e para em 9 pontos (`rules.rs`, `filters.rs`, `card_steps.rs`, `active.rs`, `end_phase.rs`). Cordelia e Razzle usam `topology_distance` e Emmitt `get_topology_service`: sem divisão ativa é a distância comum, então só NebKher exige a topologia de verdade.
- **Controle de ação** (Hanu): `CONTROL_NEXT_ACTION` (`engine/handler.py:235`, `steps/effects.py:416`): ele escolhe a próxima ação do alvo. O `session` remapeia entradas por `context['controlled_hero_id']`. O Rust para em `engine.rs`.
- **Duas cartas por turno** (Emmitt, na ultimate): O planejamento aceita uma segunda carta, o jogador marca 'pronto' e depois recupera uma das não resolvidas. Toca `phases.py`, `session.py`, `overrides.py`. O Rust para em `phases.rs` (2 pontos).
- **Iniciativa** (Emmitt, Hanu, Ignatia): Emmitt cria `REVERSED_INITIATIVE`, Hanu usa `SetCardInitiativeStep`, Ignatia usa a moeda de desempate. A ordem de resolução vem de `phases.py:364`; o Rust para em `phases.rs`. `FlipTieBreakerCoin` já existe.
- **Itens** (Min, Dodger, Snorri): Min: `ConvertCardToItemStep` e `DOUBLE_ITEMS`; Dodger: `GainItemStep`; Snorri: `SwapItemCardStep`. O Rust já guarda `items` no `HeroState` e `CardState::Item`. A consulta de `DOUBLE_ITEMS` está pronta.
- **Ultimate com efeito ao destravar** (Takahide (`ready_for_war`) e Ursafar (`unbound_fury`)): `on_ultimate_unlocked` roda quando o herói chega ao nível 8 (`steps/phases.py:273`). O Rust para em `end_phase.rs`. As demais ultimates são passivas, auras ou texto lido pelas cartas (nenhuma exige hook ao destravar).
- **Ultimate que muda regra do motor fora do script** (Dodger, Brynn, Rowenna, Cordelia, Emmitt, Hanu, Mrak): Cada uma tem um ponto de código do motor que consulta a ultimate do herói: Dodger nos filtros de casa, Brynn no `AdjacentToObstaclesFilter`, Rowenna no alcance, Cordelia na proibição de ação, Emmitt nas duas cartas, Hanu no controle de ação, Mrak no `OfferRockUltimateStep`. Ver a ficha de cada um.
- **Marcadores** (Bain (Bounty), Tigerclaw (Poison) e Rogue (Venom, teste)): Singleton por tipo, vai de herói em herói e volta ao fim da rodada. Bounty vale uma vida extra na derrota. Poison/Venom somam em ataque, defesa e iniciativa.
- **Runas** (Snorri): Quatro marcadores sob os quatro slots de turno; a runa abaixo do slot do turno atual está 'ativa'. A ultimate ativa uma segunda.
- **Vários corpos** (Razzle): O herói é 1 a 5 peças que compartilham mão, deck e descarte, agem uma por vez (`acting_piece_id`) e somem todas se uma cai.
- **Livro de magias** (Gydion): As 22 magias ficam fora da mão (`SPELLBOOK`/`OUTSIDE_SPELLBOOK`), conjuradas por `CastSpellStep`; `Wish` três vezes ganha o jogo.
- **Torreta** (Trinkets): Peça única no tabuleiro, entidade própria (`TURRET_ID`), obstáculo, usada como origem de raio.
- **Vitória alternativa** (Cutter, com 13 moedas, e Gydion, com 3 Wish): Fim de jogo fora da regra de vidas (`individual_winner_id`, `victory_condition`).
- **Estados de carta por efeito** (Ursafar, Takahide, Min, Tali): Ursafar: `is_active_base`, `enraged_active_override`; Takahide: troca com o baralho; Min: `RETIRED`; Tali: 'está no descarte'. A foto do Python marca `carta X: estado de efeito` e o trecho é pulado.
- **Moeda de desempate como regra de carta** (Ignatia): Cada carta tem texto por lado da moeda; o efeito Equilibrium deixa escolher o lado. A consulta fica no script.
- **Informação oculta** (Bain, Cordelia, Takahide, Snorri): Bain: `card_guess`; Cordelia: `card_reveal`; Takahide e Snorri: cartas viradas (`include_facedown`). A visão por jogador (`views.py`) precisa saber o que mostrar; é parte do servidor, não do motor de regras.

## 6. Lotes propostos

Um lote é o que um dev porta em sequência: os heróis dele dividem peças (grupos F) ou dividem uma área do motor. Entre lotes não sobra peça nova em comum, porque tudo que 2 ou mais heróis usam está na fundação (seção 4). A ordem vai do mais fácil ao mais difícil pelo tamanho da seção 3 e pelo que cada lote precisa da fundação. 'Tamanho' soma o dos heróis do lote (Arien = 1,0).

| Lote | Nome | Heróis | Fundação necessária | Tamanho | Linhas de efeitos | Por que juntos | Mecânicas próprias | Arquivos do motor que toca |
|---|---|---|---|---|---|---|---|---|
| 1 | Genéricos | Rowenna, Brynn, Misa | F1, F2, F10 | 4,2 | 1820 | só peças genéricas; nenhum precisa de ficha, de efeito de fim de turno nem de gancho | Misa: `PRE_ACTION_MOVEMENT`; Brynn: filtro da ultimate; Rowenna: estatística da ultimate | `steps.rs`, `filters.rs`, `rules.rs` |
| 2 | Ganchos de efeito | Sabina, Wasp, Cordelia | F1, F2, F7, F10 | 4,6 | 1831 | os ganchos F7: aura de valor, `build_on_block_steps`, `should_offer_passive`, proibição de ação | Sabina: aura + `after_push`; Wasp: `STATIC_BARRIER` e reflexo; Cordelia: `BASIC_ACTION_STAT_BONUS`, passiva concedida (playtest) | `effects/mod.rs`, `combat.rs`, `rules.rs` |
| 3 | Fichas simples | Mortimer, Wuk, Ignatia | F1, F2, F3 | 4,8 | 2298 | uma ficha de um tipo só, sem estado extra | Wuk: `MINION_BATTLE_EXCLUSION`; Ignatia: `EQUILIBRIUM` e rastro de Magma; Mortimer: Zombie que persiste | `end_phase.rs`, `state.rs` (fichas) |
| 4 | Lacaios, zonas e fim de turno | Xargatha, Dodger, Whisper | F1, F2, F5, F7, F9, F10 | 5,2 | 1868 | os três usam F9 (nascer lacaio, zona de batalha, ponto de nascimento) | Xargatha: `PETRIFY`, auras, `DELAYED_TRIGGER`; Dodger: ultimate nos filtros de casa, `REPEAT_PREVENTION`, item; Whisper: `ForceDefenseCardMovement` | `filters.rs`, `rules.rs`, `card_steps.rs` |
| 5 | Ação aninhada | Garrus, Swift, Cutter, Silverarrow | F1, F2, F4, F5, F6, F7 | 4,8 | 2018 | F4 (`PerformPrimaryActionStep`) e passivas de ultimate que repetem ação | Swift: `MINION_DEFEAT_BOUNTY`; Cutter: vitória individual; Silverarrow: `MOVEMENT_AURA_ZONE` | `engine.rs`, `combat.rs`, `steps.rs` |
| 6 | Marcadores e cartas | Bain, Tigerclaw, Takahide | F1, F2, F5, F6, F7, F8 | 5,9 | 1868 | marcadores (F8) e cartas fora da mão (F6) | Bain: Bounty e adivinhar cor; Tigerclaw: Poison, `StealCoins`, bloqueios; Takahide: `on_ultimate_unlocked`, obstáculo de casa vazia, troca com baralho | `rules.rs` (marcadores), `state.rs`, `end_phase.rs` |
| 7 | Fichas de apoio | Widget, Mrak, Trinkets | F1, F2, F3, F4, F6, F7, F10, F11 | 5,0 | 1497 | fichas com regra própria (Pyro, Rock, Barrier) e a torreta | Mrak: `DISCARD_SHIELD`, ultimate de pedra; Trinkets: torreta e `PRE_ACTION_DISCARD`; Widget: `CoDirectionalDrag` | `combat.rs`, `card_steps.rs`, `steps.rs`, `state.rs` (torreta) |
| 8 | Estados de carta e runas | Ursafar, Snorri | F1, F2, F4, F6, F7, F10 | 4,8 | 1405 | estado de carta por efeito (Ursafar) e runas (Snorri); os dois usam F4/F6 e `on_block`/passivas de ultimate | Ursafar: `ENRAGED`, `on_ultimate_unlocked`, vida extra; Snorri: `rune_slots`, duas passivas, juramentos, itens | `end_phase.rs`, `state.rs`, `combat.rs` |
| 9 | Fichas complexas | Min, Tali | F1, F2, F3, F4, F5, F6, F7, F10 | 4,5 | 1326 | fichas com efeito preso a elas (Grenade, Ice, Totem) e protocolos de mina e proteção | Min: minas, `LOS_BLOCKER`, `ConvertCardToItem`; Tali: Ice/Totem com `is_token_effect`, `sacrifice_origin_token`, `DirectionalMoveUnits` | `steps.rs`, `card_steps.rs`, `combat.rs`, `active.rs` |
| 10 | Tempo e ordem | Hanu, Emmitt | F1, F2, F3, F5, F6, F10, F11 | 3,9 | 964 | os dois mexem em iniciativa, planejamento e sessão; `DELAYED_TRIGGER` e `IMMUNITY_ENEMY_ACTIONS` em comum | Hanu: controle de ação; Emmitt: duas cartas, iniciativa invertida, Glitch | `phases.rs`, `engine.rs`, sessão |
| 11 | NebKher | NebKher | F1, F2, F3, F5, F6 | 3,6 | 723 | ilusões, topologia, carta do slot anterior: o herói mais caro | tudo | `filters.rs`, `rules.rs`, `active.rs`, `combat.rs`, `phases.rs`, `end_phase.rs`, `card_steps.rs` |
| 12 | Gydion | Gydion | F1, F2, F3, F7, F9 | 3,2 | 807 | livro de magias, 22 magias, Wish | tudo | `state.rs`, `phases.rs`, passos novos |
| 13 | Razzle | Razzle | F1, F2 | 2,6 | 535 | várias peças; só precisa de F1 e F2, então pode começar na primeira onda | tudo | `state.rs` (`create_game`), `steps.rs` |

Fora dos lotes: **Rogue** (teste, 3 efeitos, 76 linhas; só vale se alguém quiser o marcador Venom conferido) e **Knight** (3 cartas sem efeito registrado).

### 6.1 Fundação em etapas (o que o arquiteto entrega e o que cada entrega libera)

| Etapa | Grupos | Libera | Observação |
|---|---|---|---|
| 1 | F1, F2, F7 (todos os ganchos), F10 | lotes 1, 2 e 13 | F1 e F2 servem 28 e 26 heróis: tudo começa aqui. O dev de Razzle (lote 13) só precisa disto. |
| 2 | F3 (fichas), F5 (`DELAYED_TRIGGER`, `finishing_steps`), F9 | lotes 3, 4 e 12 | F3 é a peça maior (11 heróis) e a única que toca o fim da rodada e a criação das fichas. Gydion (lote 12) só precisa de F1, F2, F3, F7 e F9. |
| 3 | F4 (ação aninhada), F6 (cartas), F8 (marcadores), F11 (deslocamento em dupla) | lotes 5 a 11 | F4 é a mais delicada (aborto e contexto de ação aninhada em `engine.rs`); F11 é pequeno (Hanu e Widget). |

Observações para a ordem de execução com 5 devs:

- **Razzle, Gydion e NebKher são o caminho crítico** (tamanho 2,6 a 3,6, mas cada um mexe no motor, não só em efeitos). A ordem por facilidade os põe por último, mas a fundação os escalona: Razzle só precisa da etapa 1 (começa com os lotes 1 e 2), Gydion da etapa 2 (começa com os lotes 3 e 4) e NebKher da 3. Com 5 devs, uma sequência razoável é: etapa 1 → lotes 13, 1, 2; etapa 2 → 12, 3, 4; etapa 3 → 5 a 11 conforme os devs liberarem.
- Os lotes 1 e 2 (7 heróis) são os que têm menos risco e mais ganho: provam F1, F2, F7 e F10 em partida antes de os grandes dependerem delas.
- **Conflito de arquivos:** quase todo herói novo cria `src/effects/<herói>.rs` e acrescenta uma linha em `src/effects/mod.rs` (conflito trivial). Os lotes que tocam o mesmo arquivo do motor são 10 e 11 (`phases.rs`), 12 e 13 (`state.rs`), 5 e 7 (`combat.rs`), 6 e 8 (`end_phase.rs`, `state.rs`): convém não rodar esses pares juntos, ou combinar quem mexe primeiro.
- **Cordelia** (playtest) está no lote 2 porque exercita F7 e F10; se o pool jogável for a prioridade, ela pode ficar para o fim sem bloquear ninguém.

## 7. Ficha por herói

Cada ficha: o que o herói pede que o Rust não tem. 'Só dele' são passos e filtros que mais nenhum herói a portar usa (com linhas de Python); 'compartilhadas' vêm da fundação (grupo F entre colchetes). `--hero` imprime a mesma coisa com os argumentos e a lista por carta.

### Bain

- **pool**, 2 estrela(s), 18 efeitos em `scripts/bain_effects.py` (835 linhas, 560 de código); tamanho 2,0; lote 6.
- **Ultimate:** A Complicated Profession (`a_complicated_profession`): After you give a hero the :bounty_marker: Bounty marker, that hero discards a card, if able.
- **Só dele:** `GuessCardColorStep` (107), `RemoveMarkerStep` (32), `RevealAndResolveGuessStep` (86), `ValidateRepeatStep` (32), `HasMarkerFilter` (16)
- **Compartilhadas:** `ComputeHexStep` [F1], `PlaceMarkerStep` [F8], `CardsInContainerFilter` [F2], `ClearLineOfSightFilter` [F2]
- **Efeitos, fichas, marcadores:** sem consulta no Rust: `DELAYED_TRIGGER`; marcadores: `BOUNTY`.
- **Ganchos e passivas:** passivas `after_place_marker`.
- **Mecânicas próprias (2):** Marcador Bounty: singleton em `state.markers`, vale 1 vida extra na derrota (`steps/combat.py:599`), entra nas estatísticas do herói e sai com o fim da rodada; gatilho `after_place_marker` (ultimate); adivinhar a cor da carta de um inimigo (`state.card_guess`/`card_reveal`, a visão do jogador esconde a mão); `DELAYED_TRIGGER` com `finishing_steps`.
- **Partidas gravadas:** `tests/fixtures/traces/bain-brogan.jsonl.gz` (106 KB). Semente 1: 9 de 1501 decisões, para em efeito light_crossbow: build_steps; semente 2: 2 de 920 decisões, para em efeito a_game_of_chance: build_steps

### Brynn

- **pool**, 3 estrela(s), 17 efeitos em `scripts/brynn_effects.py` (703 linhas, 544 de código); tamanho 1,3; lote 1.
- **Ultimate:** Over the Top (`over_the_top`): While you are performing actions, all enemy heroes in play count as being adjacent to 3 or more obstacles.
- **Só dele:** `AdjacentToObstaclesFilter` (57)
- **Compartilhadas:** `CheckUnitFiltersStep` [F1], `CountStep` [F1], `AndFilter` [F2]
- **Mecânicas próprias (1):** Quase nada de motor: a ultimate `over_the_top` muda o `AdjacentToObstaclesFilter` por dentro (`filters_hex.py:340`: inimigos contam como cercados enquanto ela age). Seleção de carta por tipo de ação (`card_action_types`).
- **Partidas gravadas:** `tests/fixtures/traces/brynn-brogan.jsonl.gz` (131 KB). Semente 1: 4 de 1882 decisões, para em efeito brynn_high_ground: build_steps; semente 2: 5 de 1186 decisões, para em efeito bear_trap: build_steps

### Cordelia

- **playtest**, 2 estrela(s), 18 efeitos em `scripts/cordelia_effects.py` (771 linhas, 655 de código); tamanho 2,2; lote 2.
- **Ultimate:** Witching Hour (`witching_hour`): Enemy heroes in radius cannot perform attack actions if their Attack value is below zero.
- **Só dele:** `LoseCoinsStep` (41), `RevealHandCardStep` (68)
- **Compartilhadas:** `CollectUnitsStep` [F1], `ForEachStep` [F1], `AdjacencyFilter` [F2], `CardsInContainerFilter` [F2]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `BASIC_ACTION_STAT_BONUS`; consulta pronta, criação sem conferência: `AREA_STAT_MODIFIER`.
- **Ganchos e passivas:** ganchos `should_offer_passive`, `get_action_prevention_reason`; passivas `after_card_discard`.
- **Mecânicas próprias (3):** Herói de playtest. `BASIC_ACTION_STAT_BONUS` (precisa de `performing_card`; hoje `rules.rs` para), `AREA_STAT_MODIFIER` global, passiva concedida por efeito (`granted_passive_effect_id`; o `OfferPassive` do Rust não tem), ultimate `get_action_prevention_reason` (proíbe ataque com Ataque < 0), revelar carta da mão (`state.card_reveal`), perder moedas.
- **Partidas gravadas:** `tests/fixtures/traces/cordelia-brogan.jsonl.gz` (69 KB). Semente 1: 4 de 507 decisões, para em efeito broom_for_improvement: build_steps; semente 2: 2 de 1095 decisões, para em efeito bewitch: build_steps

### Cutter

- **pool**, 3 estrela(s), 18 efeitos em `scripts/cutter_effects.py` (744 linhas, 506 de código); tamanho 1,4; lote 5.
- **Ultimate:** Legend of the Skies (`legend_of_the_skies`): The first time each turn after you perform a primary action, you may perform the primary action of a card in the previous turn slot.
- **Só dele:** `CheckSoloWinStep` (36), `CheckZoneChangeStep` (33), `MoveTowardTargetStep` (62)
- **Compartilhadas:** `ComputeHexStep` [F1], `PerformPrimaryActionStep` [F4], `ClearLineOfSightFilter` [F2], `CountMatchFilter` [F2], `SameDirectionFromOriginFilter` [F2]
- **Ganchos e passivas:** ganchos `should_offer_passive`; passivas `after_primary_action`.
- **Mecânicas próprias (1):** Vitória individual com 13 moedas (`CheckSoloWinStep` grava `individual_winner_id`/`victory_condition`); ultimate repete a ação primária da carta do slot anterior (`PerformPrimaryActionStep`, grupo F4); `MoveTowardTargetStep`, `CheckZoneChangeStep`, linha de visão limpa. O `charge_anchor_filter` já existe no Rust (`ChargeAnchor`).
- **Partidas gravadas:** `tests/fixtures/traces/cutter-brogan.jsonl.gz` (99 KB). Semente 1: 4 de 1035 decisões, para em efeito brace_for_impact: build_steps; semente 2: 2 de 1259 decisões, para em efeito bombardment: build_steps

### Dodger

- **pool**, 1 estrela(s), 18 efeitos em `scripts/dodger_effects.py` (954 linhas, 603 de código); tamanho 1,9; lote 4.
- **Ultimate:** Tide of Darkness (`tide_of_darkness`): While you are performing an action, all spaces count as if they were in the battle zone and had a friendly minion spawn point.
- **Só dele:** `GainItemStep` (32)
- **Compartilhadas:** `ForEachStep` [F1], `MultiSelectStep` [F1], `RespawnMinionAtHexStep` [F9], `BattleZoneFilter` [F9], `CardsInContainerFilter` [F2], `SpawnPointTeamFilter` [F9]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `REPEAT_PREVENTION`; consulta pronta, criação sem conferência: `AREA_STAT_MODIFIER`.
- **Mecânicas próprias (3):** Ultimate `tide_of_darkness` mexe no motor: `filters_hex.py:562,603,633` chamam `dodger_effects._actor_has_tide_of_darkness` (toda casa conta como zona de batalha e ponto de nascimento amigo para quem age). `REPEAT_PREVENTION` (hoje `card_steps.rs` para), `GainItemStep` (item de Ataque), `AREA_STAT_MODIFIER`, renascer lacaio em casa escolhida.
- **Partidas gravadas:** `tests/fixtures/traces/dodger-brogan.jsonl.gz` (184 KB). Semente 1: 4 de 3066 decisões, para em efeito death_trap: build_steps; semente 2: 5 de 1579 decisões, para em efeito dark_ritual: build_steps

### Emmitt

- **pool**, 4 estrela(s), 18 efeitos em `scripts/emmitt_effects.py` (828 linhas, 584 de código); tamanho 2,0; lote 10.
- **Ultimate:** Alternative Timelines (`alternative_timelines`): You may play two cards each turn; if you do, after the cards are revealed, retrieve one of your unresolved cards.
- **Só dele:** `ResolveTurnStartHexStep` (38), `HasResolvedCardFilter` (21), `HasTurnStartPositionFilter` (14), `RemainedInPlaceFilter` (22)
- **Compartilhadas:** `CollectUnitsStep` [F1], `ForEachStep` [F1], `PlaceTokenBatchStep` [F3], `RemoveTokenStep` [F3], `SwapCardStep` [F6], `CardsInContainerFilter` [F2], `HasStraightLineDestinationFilter` [F2], `HasUnresolvedCardFilter` [F2], `TokenTypeFilter` [F3]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `REVERSED_INITIATIVE`; sem consulta no Rust: `DELAYED_TRIGGER`; consulta pronta, criação sem conferência: `IMMUNITY_ENEMY_ACTIONS`; fichas: `GLITCH`.
- **Ganchos e passivas:** **joga duas cartas**.
- **Mecânicas próprias (3):** Ultimate joga duas cartas por turno (`pending_second_cards`, `planning_done`, `extra_turn_card`, escolha de ordem; `phases.rs` para em 2 pontos). `REVERSED_INITIATIVE` (`phases.rs` para), `DELAYED_TRIGGER`, `IMMUNITY_ENEMY_ACTIONS`, fichas Glitch em lote com troca, posição no começo do turno (`ResolveTurnStartHexStep`; o Rust já guarda `last_turn_positions`), trocar cartas resolvidas, `state.turn_discard_log` (recuperar o que foi descartado no turno), `defense_uses_initiative` (o campo já existe no `AttackSequence`).
- **Partidas gravadas:** `tests/fixtures/traces/emmitt-brogan.jsonl.gz` (121 KB). Semente 1: 4 de 1331 decisões, para em efeito temporal_punch: build_steps; semente 2: 2 de 1485 decisões, para em efeito reverse_time: build_steps

### Garrus

- **pool**, 2 estrela(s), 18 efeitos em `scripts/garrus_effects.py` (665 linhas, 498 de código); tamanho 0,9; lote 5.
- **Ultimate:** Battle Fury (`battle_fury`): Each time after one of your resolved cards is discarded, you may perform its primary action.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `CountStep` [F1], `MayRepeatNTimesStep` [F1], `PerformPrimaryActionStep` [F4], `RelativeDistanceFilter` [F2]
- **Ganchos e passivas:** ganchos `should_offer_passive`; passivas `after_card_discard`.
- **Mecânicas próprias (0):** Só peças compartilhadas: ultimate `battle_fury` executa a ação primária de uma carta resolvida que foi descartada (`after_card_discard` + `should_offer_passive` + `PerformPrimaryActionStep`), `MayRepeatNTimesStep`, contêiner PLAYED.
- **Partidas gravadas:** `tests/fixtures/traces/garrus-brogan.jsonl.gz` (146 KB). Semente 1: 2 de 1631 decisões, para em efeito chilling_howl: build_steps; semente 2: 2 de 1768 decisões, para em efeito angry_strike: build_steps

### Gydion

- **pool**, 4 estrela(s), 24 efeitos em `scripts/gydion_effects.py` (883 linhas, 807 de código); tamanho 3,2; lote 12.
- **Ultimate:** The Archwizard (`the_archwizard`): Whenever you would add cards to the spellbook, you may cast the "Wish" spell in the spellbook instead.
- **Só dele:** `CastSpellStep` (98), `PrepareSpellbookStep` (36), `RemovePreparedSpellsStep` (80), `RestoreSpentLifeCounterStep` (47), `WishSequenceStep` (69), `CanBePlacedByActorFilter` (21)
- **Compartilhadas:** `CheckUnitFiltersStep` [F1], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `RespawnMinionAtHexStep` [F9], `AndFilter` [F2], `BattleZoneFilter` [F9], `CardsInContainerFilter` [F2], `CountMatchFilter` [F2], `MinionTypesFilter` [F9], `SpawnPointTeamFilter` [F9]
- **Efeitos, fichas, marcadores:** fichas: `FAMILIAR`.
- **Ganchos e passivas:** ganchos `should_offer_passive`; passivas `before_prepare_spellbook`.
- **Mecânicas próprias (4):** Livro de magias: 22 magias (`SPELLBOOK`/`OUTSIDE_SPELLBOOK`, `PrepareSpellbookStep`, `CastSpellStep`, `RemovePreparedSpellsStep`); `Wish` (3 usos = vitória do time, `wish_cast_count`); ultimate com `before_prepare_spellbook`; ficha Familiar; `RestoreSpentLifeCounterStep`; as magias criam efeitos (imunidade a ataque básico/não básico). 2 efeitos de carta + 22 de magia no mesmo arquivo.
- **Partidas gravadas:** `tests/fixtures/traces/gydion-brogan.jsonl.gz` (84 KB). Semente 1: 4 de 643 decisões, para em efeito elementary_abjuration: build_steps; semente 2: 2 de 1210 decisões, para em efeito cantrip: build_steps

### Hanu

- **pool**, 3 estrela(s), 18 efeitos em `scripts/hanu_effects.py` (612 linhas, 380 de código); tamanho 1,9; lote 10.
- **Ultimate:** The Ultimate Trick (`the_ultimate_trick`): You choose the next action, and how it is performed, for a hero you target with the "Hurry Up!".
- **Só dele:** `ScheduleActionControlStep` (59), `ScheduleJourneyReturnStep` (111), `SetCardInitiativeStep` (71)
- **Compartilhadas:** `CheckTargetDefeatedStep` [F1], `CoDirectionalDragStep` [F11], `AdjacencyFilter` [F2], `AndFilter` [F2], `CoMoverValidHexFilter` [F11], `HasUnresolvedCardFilter` [F2]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `CONTROL_NEXT_ACTION`; sem consulta no Rust: `DELAYED_TRIGGER`; consulta pronta, criação sem conferência: `IMMUNITY_ENEMY_ACTIONS`.
- **Mecânicas próprias (3):** `CONTROL_NEXT_ACTION` (ultimate: Hanu escolhe a ação de outro herói; `engine.rs` para, e no Python o `session` remapeia as respostas, `context['controlled_hero_id']`); `SetCardInitiativeStep` (iniciativa impressa da carta: `initiative_override`, hoje fora do `CardInst`); ida e volta (`ScheduleJourneyReturnStep`: `DELAYED_TRIGGER` + `IMMUNITY_ENEMY_ACTIONS`, troca no fim do turno).
- **Partidas gravadas:** `tests/fixtures/traces/hanu-brogan.jsonl.gz` (141 KB). Semente 1: 4 de 1824 decisões, para em efeito helping_hand: build_steps; semente 2: 2 de 1601 decisões, para em efeito fight_and_flight: build_steps

### Ignatia

- **pool**, 4 estrela(s), 17 efeitos em `scripts/ignatia_effects.py` (949 linhas, 693 de código); tamanho 1,6; lote 3.
- **Ultimate:** Chaos Incarnate (`chaos_incarnate`): The first time each turn after you perform a primary action, you may flip the Tie Breaker coin; if you do, you may perform that action again, choosing different targets.
- **Só dele:** `PlaceTokenTrailStep` (75)
- **Compartilhadas:** `CountStep` [F1], `PlaceTokenStep` [F3], `AndFilter` [F2], `CountMatchFilter` [F2], `HasStraightLineDestinationFilter` [F2], `NotInStraightLineFilter` [F2], `TokenTypeFilter` [F3]
- **Efeitos, fichas, marcadores:** sem consulta no Rust: `EQUILIBRIUM`; fichas: `MAGMA`.
- **Mecânicas próprias (1):** `EQUILIBRIUM` (escolher o lado da moeda de desempate; a consulta fica dentro do script), ultimate `chaos_incarnate` vira a moeda no meio do turno (`FlipTieBreakerCoinStep`, que o Rust já tem; a ultimate não tem classe de efeito, o script a reconhece pelo id), texto por lado da moeda, `PlaceTokenTrailStep` (rastro de Magma), `MoveUnitStep` com `success_output_key`/`crossed_obstacles_output_key`, `CountMatchFilter(include_tokens)`.
- **Partidas gravadas:** `tests/fixtures/traces/ignatia-brogan.jsonl.gz` (142 KB). Semente 1: 2 de 1466 decisões, para em efeito chaos_bolt: build_steps; semente 2: 2 de 1643 decisões, para em efeito abrupt_combustion: build_steps

### Min

- **pool**, 2 estrela(s), 18 efeitos em `scripts/min_effects.py` (924 linhas, 699 de código); tamanho 2,6; lote 9.
- **Ultimate:** Flurry of Blows (`flurry_of_blows`): Each time after you perform an attack action, you may repeat it once on a different target.
- **Só dele:** `ApplyAfterAttackCardTextStep` (73), `ConvertCardToItemStep` (52)
- **Compartilhadas:** `CountStep` [F1], `ForEachStep` [F1], `MultiSelectStep` [F1], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `TokenTypeFilter` [F3]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `LOS_BLOCKER`; sem consulta no Rust: `DELAYED_TRIGGER`; consulta pronta, criação sem conferência: `DOUBLE_ITEMS`; fichas: `GRENADE`, `MINE_BLAST`, `MINE_DUD`, `SMOKE_BOMB`.
- **Ganchos e passivas:** ganchos `should_offer_passive`; passivas `after_attack`.
- **Mecânicas próprias (4):** Fichas Smoke Bomb e Grenade (explode no fim do turno, `DELAYED_TRIGGER`); minas (`MINE_BLAST`/`MINE_DUD`, viradas, atravessáveis; `TriggerMineStep`/`MinePathChoiceStep` no movimento; hoje `steps.rs` e `card_steps.rs` param); `LOS_BLOCKER` (`steps.rs` para); `DOUBLE_ITEMS` (consulta pronta); `ConvertCardToItemStep` (carta vira item, estado `RETIRED`); `ApplyAfterAttackCardTextStep`; ultimate repete o ataque (`after_attack`).
- **Partidas gravadas:** `tests/fixtures/traces/min-brogan.jsonl.gz` (138 KB). Semente 1: 2 de 1058 decisões, para em efeito fast_as_lightning: build_steps; semente 2: 2 de 2060 decisões, para em efeito crane_stance: build_steps

### Misa

- **pool**, 2 estrela(s), 18 efeitos em `scripts/misa_effects.py` (723 linhas, 511 de código); tamanho 1,2; lote 1.
- **Ultimate:** Power Overwhelming (`power_overwhelming`): Whenever you choose one, you may choose two different options instead, in any order. Each time after you place yourself, an enemy hero adjacent to you discards a card, if able.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `CheckDistanceStep` [F1], `BetweenHexesFilter` [F2], `CountMatchFilter` [F2], `RelativeDistanceFilter` [F2]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `PRE_ACTION_MOVEMENT`; consulta pronta, criação sem conferência: `AREA_STAT_MODIFIER`.
- **Mecânicas próprias (1):** `PRE_ACTION_MOVEMENT` (`steps.rs` para), `AREA_STAT_MODIFIER` (criação), ultimate 'escolher duas opções' (dentro dos scripts), `BetweenHexesFilter`, `CheckDistanceStep`.
- **Partidas gravadas:** `tests/fixtures/traces/misa-brogan.jsonl.gz` (91 KB). Semente 1: 4 de 699 decisões, para em efeito focus: build_steps; semente 2: 2 de 1395 decisões, para em efeito challenge_accepted: build_steps

### Mortimer

- **pool**, 3 estrela(s), 18 efeitos em `scripts/mortimer_effects.py` (1091 linhas, 958 de código); tamanho 1,7; lote 3.
- **Ultimate:** Master of Puppets (`master_of_puppets`): Whenever you would choose up to three times, you may choose up to five times instead.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `AddContextValueStep` [F1], `CountStep` [F1], `MoveTokenStep` [F3], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `AndFilter` [F2], `CountMatchFilter` [F2], `TokenTypeFilter` [F3]
- **Efeitos, fichas, marcadores:** fichas: `ZOMBIE`.
- **Mecânicas próprias (0):** Só fichas Zombie (algumas persistem no fim da rodada), `MoveTokenStep` (a ficha empurra), trocar lacaio por ficha, `AddContextValueStep`; ultimate 'até 5 vezes' dentro dos scripts. Depende do grupo F3.
- **Partidas gravadas:** `tests/fixtures/traces/mortimer-brogan.jsonl.gz` (176 KB). Semente 1: 4 de 2112 decisões, para em efeito corpse_slam: build_steps; semente 2: 2 de 2057 decisões, para em efeito awaken: build_steps

### Mrak

- **pool**, 3 estrela(s), 17 efeitos em `scripts/mrak_effects.py` (524 linhas, 402 de código); tamanho 1,8; lote 7.
- **Ultimate:** Rock and a Hard Place (`rock_and_a_hard_place`): Once per turn, after you place one or more :rock_token: Rock tokens into one or more spaces adjacent to one or more enemy heroes, each of those heroes discards a card, if able.
- **Só dele:** `OfferRockUltimateStep` (103), `PlaceTokensInLineStep` (84), `FarthestEmptyAdjacentFilter` (62), `MaxEmptySpacesInLineFilter` (51)
- **Compartilhadas:** `PlaceTokenBatchStep` [F3], `PlaceTokenStep` [F3], `AdjacentToTerrainFilter` [F2], `CountMatchFilter` [F2], `SameDirectionFromOriginFilter` [F2], `TokenTypeFilter` [F3]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `DISCARD_SHIELD`; fichas: `ROCK`.
- **Mecânicas próprias (2):** `DISCARD_SHIELD` (cartas-escudo; `card_steps.rs` e `combat.rs` param), fichas Rock, `OfferRockUltimateStep` (ultimate `rock_and_a_hard_place`, nível 8, oferece pedra depois de colocar pedras, `markers.py:683`), `PlaceTokensInLineStep`, `PlaceTokenBatchStep`, filtros de linha.
- **Partidas gravadas:** `tests/fixtures/traces/mrak-brogan.jsonl.gz` (152 KB). Semente 1: 2 de 1210 decisões, para em efeito fissure: build_steps; semente 2: 2 de 2594 decisões, para em efeito boulder_rush: build_steps

### NebKher

- **pool**, 4 estrela(s), 18 efeitos em `scripts/nebkher_effects.py` (884 linhas, 723 de código); tamanho 3,6; lote 11.
- **Ultimate:** What the Hell Are You? (`what_the_hell_are_you`): Each time after you laugh diabolically as part of performing an action, all enemy heroes in radius discard a card, or are defeated.
- **Só dele:** `LaughStep` (36), `PerformCardActionStep` (226), `SwapResolvedCardsStep` (77), `AdjacentToTokenFilter` (51), `HasPreviousSlotCardFilter` (17)
- **Compartilhadas:** `ChooseCardColorStep` [F6], `CollectUnitsStep` [F1], `ForEachStep` [F1], `ForceDiscardByColorStep` [F6], `PlaceTokenStep` [F3], `CardsInContainerFilter` [F2], `CountMatchFilter` [F2], `TokenTypeFilter` [F3]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `AFTER_CARDS_PLAYED_TRIGGER`, `TOPOLOGY_ISOLATION`, `TOPOLOGY_SPLIT`; sem consulta no Rust: `ILLUSION_MINION_EQUIVALENCE`; fichas: `ILLUSION`.
- **Ganchos e passivas:** passivas `after_laugh`.
- **Mecânicas próprias (6):** Ilusões (ficha Illusion + `ILLUSION_MINION_EQUIVALENCE`: conta como lacaio; o Rust para em `filters.rs`, `steps.rs`, `combat.rs`); topologia (`TOPOLOGY_SPLIT`/`ISOLATION`, o tabuleiro se divide; 9 pontos de `not_ported` no Rust); `AFTER_CARDS_PLAYED_TRIGGER` (`phases.rs` para); `PerformCardActionStep` (executa a carta do slot anterior de um inimigo, trocando fichas por ilusões e pulando marcadores); `LaughStep` + `after_laugh`; trocar cartas resolvidas; nomear cor.
- **Partidas gravadas:** `tests/fixtures/traces/nebkher-brogan.jsonl.gz` (142 KB). Semente 1: 4 de 1422 decisões, para em efeito fleeting_image: build_steps; semente 2: 5 de 1833 decisões, para em efeito diabolical_laughter: build_steps

### Razzle

- **pool**, 4 estrela(s), 18 efeitos em `scripts/razzle_effects.py` (614 linhas, 535 de código); tamanho 2,6; lote 13.
- **Ultimate:** Twin Strike (`twin_strike`): After you perform a basic attack action, another one of you may repeat it once, targeting a different unit.
- **Só dele:** `RazzleMirroredPushStep` (244), `RemoveHeroPieceStep` (79), `SetActingPieceStep` (26), `SpawnHeroPieceStep` (102), `CanRepeatFilter` (7), `HeroPieceFilter` (22)
- **Compartilhadas:** `AddContextValueStep` [F1], `CountStep` [F1], `CountMatchFilter` [F2]
- **Mecânicas próprias (3):** Herói de várias peças: `create_game` recusa (`state.rs`: 'herói de várias peças ainda não existe no Rust'), `piece_supply` 4, peças em `misc_entities`, `acting_piece_id`, mão e descarte compartilhados; `SetActingPiece`/`SpawnHeroPiece`/`RemoveHeroPiece`/`RazzleMirroredPush`. O Rust tem só o stub `ChooseActingPiece`. A fixture dele está em `tests/fixtures/traces-pendentes/`.
- **Partidas gravadas:** `tests/fixtures/traces-pendentes/razzle-brogan.jsonl.gz` (118 KB). O Rust nem cria a partida (ver seção 8).

### Rogue

- **teste**, sem estrela(s), 3 efeitos em `scripts/rogue_effects.py` (108 linhas, 76 de código); tamanho 0,4; fora dos lotes.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `PlaceMarkerStep` [F8], `SwapCardStep` [F6]
- **Efeitos, fichas, marcadores:** marcadores: `VENOM`.
- **Ganchos e passivas:** ganchos `get_steps` ×3.
- **Mecânicas próprias (1):** Herói de teste (5 cartas, 3 efeitos, 108 linhas): `get_steps` sobrescrito, marcador Venom, `PlaceMarkerStep`, `SwapCardStep`.

### Rowenna

- **pool**, 2 estrela(s), 18 efeitos em `scripts/rowenna_effects.py` (1073 linhas, 765 de código); tamanho 1,6; lote 1.
- **Ultimate:** Fabled Lance (`fabled_lance`): All your attack actions gain the "Ranged" subtype, target a unit in range, and count as having a printed Range value of 2.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `CheckUnitTypeStep` [F1], `CountStep` [F1], `AdjacencyFilter` [F2], `CardsInContainerFilter` [F2]
- **Mecânicas próprias (1):** Quase nada de motor: ultimate `fabled_lance` (ataques viram à distância com alcance impresso 2) pela consulta de estatística (`engine.stats.get_computed_stat`); `DefeatUnitStep(assist_multiplier)`.
- **Partidas gravadas:** `tests/fixtures/traces/rowenna-brogan.jsonl.gz` (117 KB). Semente 1: 2 de 1540 decisões, para em efeito code_of_chivalry: build_steps; semente 2: 11 de 1262 decisões, para em efeito code_of_chivalry: build_steps

### Sabina

- **pool**, 1 estrela(s), 18 efeitos em `scripts/sabina_effects.py` (841 linhas, 552 de código); tamanho 1,0; lote 2.
- **Ultimate:** Big Sodding Gun (`big_sodding_gun`): Your basic attack has +2 :range: Range and +2 :attack: Attack. If you push an enemy hero, that hero discards a card, or is defeated.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `CountStep` [F1], `ForEachStep` [F1], `MayRepeatNTimesStep` [F1], `MultiSelectStep` [F1], `AdjacencyFilter` [F2]
- **Ganchos e passivas:** ganchos `get_stat_auras`; passivas `after_push`.
- **Mecânicas próprias (0):** Ultimate `big_sodding_gun`: `get_stat_auras` (+2 alcance e +2 ataque no ataque básico) e passiva `after_push` (o Rust já dispara `after_push`); `PushUnitStep(collision_output_key)`. Depende do gancho F7.
- **Partidas gravadas:** `tests/fixtures/traces/sabina-brogan.jsonl.gz` (87 KB). Semente 1: 4 de 885 decisões, para em efeito listen_up: build_steps; semente 2: 2 de 1052 decisões, para em efeito back_to_back: build_steps

### Silverarrow

- **pool**, 2 estrela(s), 18 efeitos em `scripts/silverarrow_effects.py` (740 linhas, 520 de código); tamanho 1,3; lote 5.
- **Ultimate:** Wild Hunt (`wild_hunt`): Each time before you perform an action, you may move 2 spaces in a straight line.
- **Só dele:** `ComputeDistanceStep` (55)
- **Compartilhadas:** `CheckUnitTypeStep` [F1], `CountMatchFilter` [F2]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `MOVEMENT_AURA_ZONE`; sem consulta no Rust: `DELAYED_TRIGGER`.
- **Ganchos e passivas:** passivas `before_action`.
- **Mecânicas próprias (1):** `MOVEMENT_AURA_ZONE` (Trailblazer; `steps.rs` para), `DELAYED_TRIGGER`, `ComputeDistanceStep`, `FastTravel` com `require_zone_change` (o Rust já tem), ultimate `before_action` (move 2 em linha reta).
- **Partidas gravadas:** `tests/fixtures/traces/silverarrow-brogan.jsonl.gz` (146 KB). Semente 1: 4 de 1444 decisões, para em efeito grasping_roots: build_steps; semente 2: 5 de 1784 decisões, para em efeito disorient: build_steps

### Snorri

- **pool**, 4 estrela(s), 18 efeitos em `scripts/snorri_effects.py` (904 linhas, 765 de código); tamanho 2,7; lote 8.
- **Ultimate:** Rune Mastery (`rune_mastery`): Each time you perform an action, choose one inactive rune; that rune counts as a second active rune for this action.
- **Só dele:** `ChooseRuneStep` (64), `PlaceRunesStep` (71), `SnapshotAdjacentHeroesStep` (48), `SwapItemCardStep` (76), `ContextIdsFilter` (9)
- **Compartilhadas:** `CheckUnitTypeStep` [F1], `CountStep` [F1], `ForceDiscardByColorStep` [F6], `SwapCardStep` [F6], `AndFilter` [F2]
- **Efeitos, fichas, marcadores:** consulta pronta, criação sem conferência: `IMMUNITY_ENEMY_ACTIONS`; runas: `ANVIL`, `AXE`, `BIRD`, `HORN`.
- **Ganchos e passivas:** ganchos `build_on_block_steps` ×3, `get_passive_configs`, `should_offer_passive`; passivas `before_action`, `before_defense`.
- **Mecânicas próprias (3):** Runas: `hero.rune_slots` (4 marcadores sob os slots de turno), `PlaceRunesStep`, `ChooseRuneStep`, 'runa ativa' consultada nas cartas; ultimate com duas passivas (`before_action` e `before_defense`, `get_passive_configs`); `build_on_block_steps` (juramentos); `IMMUNITY_ENEMY_ACTIONS`; itens (`SwapItemCardStep`, estado `ITEM`); trocar carta, forçar descarte por cor, `SnapshotAdjacentHeroesStep`. A chave `snorri_ult_rune_defense` já está em `PER_DEFENSE_KEYS` do Rust.
- **Partidas gravadas:** `tests/fixtures/traces/snorri-brogan.jsonl.gz` (105 KB). Semente 1: 17 de 1306 decisões, para em efeito runic_dagger: build_steps; semente 2: 5 de 1218 decisões, para em efeito inscribe_the_runes: build_steps

### Swift

- **pool**, 3 estrela(s), 18 efeitos em `scripts/swift_effects.py` (693 linhas, 494 de código); tamanho 1,2; lote 5.
- **Ultimate:** Bullet Time (`bullet_time`): After you resolve a basic card, you may perform the primary action on that card; you cannot target the same enemy hero twice in the same turn this way.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `ForEachStep` [F1], `MultiSelectStep` [F1], `PerformPrimaryActionStep` [F4], `AdjacentToTerrainFilter` [F2], `NotInStraightLineFilter` [F2]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `MINION_DEFEAT_BOUNTY`; sem consulta no Rust: `DELAYED_TRIGGER`.
- **Ganchos e passivas:** ganchos `should_offer_passive`; passivas `after_basic_action`.
- **Mecânicas próprias (1):** `MINION_DEFEAT_BOUNTY` (`combat.rs` para em 2 pontos), `DELAYED_TRIGGER`, ultimate `bullet_time` (`PerformPrimaryActionStep` depois de carta básica, sem repetir alvo), `AdjacentToTerrainFilter`, `FastTravelSequence(unit_id)`.
- **Partidas gravadas:** `tests/fixtures/traces/swift-brogan.jsonl.gz` (102 KB). Semente 1: 4 de 1091 decisões, para em efeito reload: build_steps; semente 2: 2 de 1305 decisões, para em efeito bounce: build_steps

### Takahide

- **pool**, 4 estrela(s), 20 efeitos em `scripts/takahide_effects.py` (726 linhas, 488 de código); tamanho 1,9; lote 6.
- **Ultimate:** Ready for War (`ready_for_war`): Return your silver card to your deck and take two gold cards from your deck into your hand. ( You now have a total hand size of 6 cards. )
- **Só dele:** `SwapWithDeckCardStep` (119)
- **Compartilhadas:** `ForceDiscardByColorStep` [F6], `SwapCardStep` [F6], `CardsInContainerFilter` [F2], `HasUnresolvedCardFilter` [F2]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `EMPTY_HEX_OBSTACLE`.
- **Ganchos e passivas:** **`on_ultimate_unlocked`**.
- **Mecânicas próprias (3):** `on_ultimate_unlocked` (a ultimate devolve a prata e traz 2 douradas à mão, mão de 6; `end_phase.rs` para), `EMPTY_HEX_OBSTACLE` (`rules.rs` para), `SwapWithDeckCardStep` (troca a carta dourada com o baralho; 2 cartas (Sting Like a Bee e Strike Like a Tiger) começam no baralho e o Rust já trata `starts_in_deck`), seleção por cor/estado/`include_facedown`. 20 efeitos.
- **Partidas gravadas:** `tests/fixtures/traces/takahide-brogan.jsonl.gz` (99 KB). Semente 1: 4 de 963 decisões, para em efeito come_to_aid: build_steps; semente 2: 5 de 1222 decisões, para em efeito bushido: build_steps

### Tali

- **pool**, 3 estrela(s), 18 efeitos em `scripts/tali_effects.py` (717 linhas, 627 de código); tamanho 1,9; lote 9.
- **Ultimate:** Reign of Winter (`reign_of_winter`): Each time after you defeat a minion with your basic attack, an enemy hero in radius discards a card of the color of your choice, if able.
- **Só dele:** `DirectionalMoveUnitsStep` (136)
- **Compartilhadas:** `ChooseCardColorStep` [F6], `ForceDiscardByColorStep` [F6], `MayRepeatNTimesStep` [F1], `PerformPrimaryActionStep` [F4], `PlaceTokenStep` [F3], `RecordTargetStep` [F1], `CardsInContainerFilter` [F2]
- **Efeitos, fichas, marcadores:** sem consulta no Rust: `DELAYED_TRIGGER`; consulta pronta, criação sem conferência: `AREA_STAT_MODIFIER`; fichas: `ICE`, `TOTEM`.
- **Ganchos e passivas:** ganchos `should_offer_passive`; passivas `after_attack`.
- **Mecânicas próprias (2):** Fichas Ice (-1 iniciativa por ficha adjacente: `AREA_STAT_MODIFIER` preso a ficha, `is_token_effect`/`origin_id_key`) e Totem (`MINION_PROTECTION` com `sacrifice_origin_token`; `combat.rs` já comenta o caso); `DirectionalMoveUnitsStep`; `DELAYED_TRIGGER` (Blizzard repete no fim do turno); cartas que dependem de 'estar no descarte'; `PerformPrimaryActionStep`; `ChooseCardColorStep`; ultimate `after_attack`.
- **Partidas gravadas:** `tests/fixtures/traces/tali-brogan.jsonl.gz` (86 KB). Semente 1: 2 de 972 decisões, para em efeito commune_with_spirits: build_steps; semente 2: 2 de 882 decisões, para em efeito cold_snap: build_steps

### Tigerclaw

- **pool**, 1 estrela(s), 18 efeitos em `scripts/tigerclaw_effects.py` (1111 linhas, 820 de código); tamanho 1,9; lote 6.
- **Ultimate:** Cloak and Daggers (`cloak_and_daggers`): After you perform a basic action, you may repeat it once; if you repeat an attack action, you cannot target the same unit.
- **Só dele:** `StealCoinsStep` (50), `SpaceBehindEmptyFilter` (49), `TerrainFilter` (16)
- **Compartilhadas:** `ComputeHexStep` [F1], `CountStep` [F1], `PlaceMarkerStep` [F8]
- **Efeitos, fichas, marcadores:** marcadores: `POISON`.
- **Ganchos e passivas:** ganchos `should_offer_passive`, `build_on_block_steps` ×4; passivas `after_basic_action`.
- **Mecânicas próprias (1):** Marcador Poison (-1/-2 em ataque, defesa e iniciativa: o item 'Marcadores' de `rules.rs` está vazio), `StealCoinsStep`, `build_on_block_steps` (Evade, Parry, Riposte, Sidestep), ultimate `after_basic_action` (repete ação básica sem repetir alvo), `SpaceBehindEmptyFilter`, `TerrainFilter`.
- **Partidas gravadas:** `tests/fixtures/traces/tigerclaw-brogan.jsonl.gz` (161 KB). Semente 1: 2 de 2170 decisões, para em efeito blink_strike: build_steps; semente 2: 2 de 1592 decisões, para em efeito blend_into_shadows: build_steps

### Trinkets

- **pool**, 3 estrela(s), 18 efeitos em `scripts/trinkets_effects.py` (722 linhas, 523 de código); tamanho 2,2; lote 7.
- **Ultimate:** Unlimited Firepower (`unlimited_firepower`): Gain +1 :range: Range and +1 :radius: Radius.
- **Só dele:** `PlaceTurretStep` (54), `RemoveTurretStep` (32)
- **Compartilhadas:** `CheckDistanceStep` [F1], `CheckUnitFiltersStep` [F1], `ForEachStep` [F1], `MayRepeatNTimesStep` [F1], `MultiSelectStep` [F1], `PlaceTokenStep` [F3], `RecordTargetStep` [F1]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `PRE_ACTION_DISCARD`; consulta pronta, criação sem conferência: `AREA_STAT_MODIFIER`; fichas: `BARRIER`.
- **Ganchos e passivas:** ganchos `get_stat_auras`.
- **Mecânicas próprias (4):** Torreta (`Turret` em `misc_entities`, `PlaceTurretStep`/`RemoveTurretStep`: entidade nova que conta como obstáculo; o `EntityKind` do Rust só tem Hero, Minion e Token), fichas Barrier (+1 defesa por ficha adjacente: `AREA_STAT_MODIFIER` + `is_token_effect`), `PRE_ACTION_DISCARD` (`steps.rs` para), `get_stat_auras` (ultimate +1 alcance e raio), `CheckDistanceStep`, `RecordTargetStep`.
- **Partidas gravadas:** `tests/fixtures/traces/trinkets-brogan.jsonl.gz` (123 KB). Semente 1: 4 de 1108 decisões, para em efeito early_prototype: build_steps; semente 2: 2 de 1582 decisões, para em efeito disruptor_jolt: build_steps

### Ursafar

- **pool**, 2 estrela(s), 18 efeitos em `scripts/ursafar_effects.py` (1182 linhas, 640 de código); tamanho 2,1; lote 8.
- **Ultimate:** Unbound Fury (`unbound_fury`): You are always enraged, and all your resolved cards count as active.
- **Só dele:** `CheckUnitOnBoardStep` (18), `SpendAdditionalLifeCounterStep` (67)
- **Compartilhadas:** `CheckTargetDefeatedStep` [F1], `CheckUnitTypeStep` [F1], `CombineBooleanContextStep` [F1], `ForEachStep` [F1], `MultiSelectStep` [F1], `PerformPrimaryActionStep` [F4], `AdjacencyFilter` [F2]
- **Efeitos, fichas, marcadores:** sem consulta no Rust: `ENRAGED`.
- **Ganchos e passivas:** **`on_ultimate_unlocked`**.
- **Mecânicas próprias (3):** `ENRAGED` (dura a rodada; ultimate `unbound_fury`: sempre enfurecida e cartas resolvidas contam como ativas, via `on_ultimate_unlocked`, `end_phase.rs` para); estado de carta `is_active_base`/`enraged_active_override` (hoje fora do `CardInst`; a foto do Python marca esses pontos como 'estado de efeito' e o trecho é pulado); `SpendAdditionalLifeCounterStep`; `CheckTargetDefeatedStep`, `CheckUnitOnBoardStep`; seleção de carta `card_is_active`.
- **Partidas gravadas:** `tests/fixtures/traces/ursafar-brogan.jsonl.gz` (160 KB). Semente 1: 2 de 2553 decisões, para em efeito claws_that_catch: build_steps; semente 2: 2 de 1103 decisões, para em efeito angry_roar: build_steps

### Wasp

- **pool**, 1 estrela(s), 18 efeitos em `scripts/wasp_effects.py` (898 linhas, 624 de código); tamanho 1,4; lote 2.
- **Ultimate:** High Voltage (`high_voltage`): Each time after you perform a basic skill, you may defeat an enemy minion in radius; an enemy hero who was adjacent to that minion discards a card, if able.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `CheckUnitTypeStep` [F1], `CombineBooleanContextStep` [F1], `ForEachStep` [F1], `MayRepeatNTimesStep` [F1], `MultiSelectStep` [F1], `NotInStraightLineFilter` [F2], `RelativeDistanceFilter` [F2]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `STATIC_BARRIER`.
- **Ganchos e passivas:** ganchos `build_on_block_steps` ×2; passivas `after_basic_skill`.
- **Mecânicas próprias (1):** `STATIC_BARRIER` (`rules.rs` para; barreira por raio), `PLACEMENT_PREVENTION` bloqueando SWAP/PLACE (já existe), `build_on_block_steps` (Deflect/Reflect Projectiles), ultimate `after_basic_skill`, `CombineBooleanContextStep`, `PushUnitStep(collision_output_key)`.
- **Partidas gravadas:** `tests/fixtures/traces/wasp-brogan.jsonl.gz` (123 KB). Semente 1: 2 de 931 decisões, para em efeito magnetic_dagger: build_steps; semente 2: 2 de 2056 decisões, para em efeito lift_up: build_steps

### Whisper

- **pool**, 2 estrela(s), 18 efeitos em `scripts/whisper_effects.py` (1418 linhas, 680 de código); tamanho 1,8; lote 4.
- **Ultimate:** Grim Reaper (`grim_reaper`): When performing basic actions, you may choose one, or both.
- **Só dele:** `ForceDefenseCardMovementStep` (180), `UnitOnSpawnPointFilter` (17)
- **Compartilhadas:** `CountStep` [F1], `ForEachStep` [F1], `MultiSelectStep` [F1], `AndFilter` [F2], `BattleZoneFilter` [F9], `CardsInContainerFilter` [F2]
- **Efeitos, fichas, marcadores:** consulta pronta, criação sem conferência: `IMMUNITY_ENEMY_ACTIONS`.
- **Mecânicas próprias (1):** `IMMUNITY_ENEMY_ACTIONS` (criação), `UnitOnSpawnPointFilter`, `BattleZoneFilter`, `AdjacentSpawnPointFilter(minion_only/battle_zone_only)`, `ForceDefenseCardMovementStep` (o defensor se move com a carta de defesa), ultimate 'ambas as opções' dentro dos scripts. É o maior arquivo (1.418 linhas).
- **Partidas gravadas:** `tests/fixtures/traces/whisper-brogan.jsonl.gz` (177 KB). Semente 1: 2 de 3087 decisões, para em efeito death_seeker: build_steps; semente 2: 2 de 1406 decisões, para em efeito crimson_trail: build_steps

### Widget

- **pool**, 3 estrela(s), 18 efeitos em `scripts/widget_effects.py` (667 linhas, 572 de código); tamanho 1,0; lote 7.
- **Ultimate:** Dragon Knight (`dragon_knight`): Each time after you perform a movement action, you may perform the primary action on one of your faceup skill cards.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `CoDirectionalDragStep` [F11], `MoveTokenStep` [F3], `PerformPrimaryActionStep` [F4], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `CoMoverValidHexFilter` [F11], `TokenTypeFilter` [F3]
- **Efeitos, fichas, marcadores:** fichas: `PYRO`.
- **Ganchos e passivas:** ganchos `should_offer_passive`; passivas `after_movement`.
- **Mecânicas próprias (0):** Ficha Pyro (única; move, troca, algumas cartas a fazem persistir), `MoveTokenStep`, `CoDirectionalDragStep` + `CoMoverValidHexFilter` (com Hanu), `PerformPrimaryActionStep` (ultimate `after_movement` e Fight As One).
- **Partidas gravadas:** `tests/fixtures/traces/widget-brogan.jsonl.gz` (99 KB). Semente 1: 4 de 1043 decisões, para em efeito diversionary_strike: build_steps; semente 2: 2 de 1262 decisões, para em efeito all_aboard: build_steps

### Wuk

- **pool**, 3 estrela(s), 18 efeitos em `scripts/wuk_effects.py` (805 linhas, 647 de código); tamanho 1,4; lote 3.
- **Ultimate:** March of Nature (`march_of_nature`): Each time after you resolve a card, you may place a :tree_token: Tree token in radius.
- **Só dele:** nenhuma peça nova exclusiva.
- **Compartilhadas:** `CollectUnitsStep` [F1], `ForEachStep` [F1], `MayRepeatNTimesStep` [F1], `PlaceTokenStep` [F3], `RemoveTokenStep` [F3], `BetweenHexesFilter` [F2], `CardsInContainerFilter` [F2], `CountMatchFilter` [F2], `TokenTypeFilter` [F3]
- **Efeitos, fichas, marcadores:** tipos que o Rust consulta e para: `MINION_BATTLE_EXCLUSION`; fichas: `TREE`.
- **Ganchos e passivas:** passivas `after_resolve_card`.
- **Mecânicas próprias (1):** Fichas Tree (algumas persistem), `MINION_BATTLE_EXCLUSION` (`end_phase.rs` para), passiva `after_resolve_card` (o Rust já dispara), `BetweenHexesFilter` (Trample/Angry Stampede), duração `PASSIVE`.
- **Partidas gravadas:** `tests/fixtures/traces/wuk-brogan.jsonl.gz` (166 KB). Semente 1: 4 de 1318 decisões, para em efeito mystic_saplings: build_steps; semente 2: 2 de 2745 decisões, para em efeito gifts_of_nature: build_steps

### Xargatha

- **pool**, 1 estrela(s), 18 efeitos em `scripts/xargatha_effects.py` (731 linhas, 585 de código); tamanho 1,4; lote 4.
- **Ultimate:** Metamorphosis (`metamorphosis`): Gain +1 :movement: Movement and +1 :initiative: Initiative for each enemy unit adjacent to you. You may move through obstacles.
- **Só dele:** `CountAdjacentEnemiesStep` (49)
- **Compartilhadas:** `CountStep` [F1], `MinionTypesFilter` [F9]
- **Efeitos, fichas, marcadores:** sem consulta no Rust: `DELAYED_TRIGGER`, `PETRIFY`.
- **Ganchos e passivas:** ganchos `get_stat_auras`, `get_movement_aura`.
- **Mecânicas próprias (1):** `PETRIFY` (heróis inimigos contam como herói e terreno e não fazem movimento; `validation_terrain.py:224`; o Rust não consulta), `DELAYED_TRIGGER` (fim da rodada: derrota lacaio antes da batalha), `get_stat_auras` + `get_movement_aura` (ultimate Metamorphosis; `steps.rs` para), `MinionTypesFilter`, `CountAdjacentEnemiesStep`, `AttackSequenceStep(range_bonus_key)`.
- **Partidas gravadas:** `tests/fixtures/traces/xargatha-brogan.jsonl.gz` (113 KB). Semente 1: 2 de 666 decisões, para em efeito cleave: build_steps; semente 2: 11 de 1833 decisões, para em efeito cleave: build_steps

## 8. Partidas gravadas (Tarefa 2)

Cada herói do pool ainda não portado jogou 2 partidas contra o Brogan (sementes 1 e 2, LONG, `forgotten_island`), gravadas com `tools/conferencia/trace_games.py` e comprimidas com `gzip -9`. Comando:

```
REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
PYTHONHASHSEED=0 PYTHONPATH=$REF/src taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python \
    tools/conferencia/trace_games.py --red <Herói> --blue Brogan --seeds 1-2 \
    --map forgotten_island --game-type LONG --out /tmp/<herói>-brogan.jsonl
gzip -9 /tmp/<herói>-brogan.jsonl   # depois mover para tests/fixtures/traces/
```

- **O teste passa:** `cargo test --release --test trace` dá 2 de 2 com as fixtures novas (`initial_state_matches_the_reference` e `games_follow_the_reference`).
- **Resultado:** 31 heróis (os 30 do pool a portar mais Cordelia), 62 partidas, todas terminaram em `game_over` no Python; nenhum herói falhou nem precisou de outro mapa ou de outro modo. Tamanho: **4,0 MB** comprimidos (média 126 KB por herói; de 69 KB a 184 KB), abaixo do teto de ~10 MB, então ficaram as duas sementes.
- **Razzle:** o `create_game` do Rust recusa o herói ('herói de várias peças ainda não existe no Rust'), o que derrubaria os dois testes de `tests/trace.rs`. A fixture ficou em `tests/fixtures/traces-pendentes/razzle-brogan.jsonl.gz`, que o teste não lê. Quando o Rust criar a partida da Razzle, o dev dela move o arquivo para `tests/fixtures/traces/` (`git mv`).
- **Ajuste em `tests/trace.rs` (uma linha):** quando o 'não portado' dispara ao processar a resposta da **última** decisão de um trecho, o `replay` devolvia `n == total` e o `segment` seguia adiante com a pilha já inconsistente, falhando com 'pilha vazia sem decisão' (aconteceu em `ursafar-brogan`, semente 1, fim da rodada 35: `on_ultimate_unlocked`). Agora esse caso conta como fim do trecho. Com Arien × Brogan isso nunca aparecia.
- **Todas as partidas novas param no primeiro efeito de carta não portado** (`build_steps` ou `build_defense_steps`), entre a 2ª e a 17ª decisão. Isso é o esperado: a conferência de cada herói começa daí. Os trechos a partir de cada ponto de retomada (`points`) também só avançam até o primeiro efeito não portado, e os pulados por estado não modelado (marcador, ficha, estado de carta) aparecem como 'pulado' no relatório do teste.

| Herói | Arquivo | KB | Semente 1 | Semente 2 |
|---|---|---|---|---|
| Bain | `traces/bain-brogan.jsonl.gz` | 106 | 9 de 1501: light_crossbow: build_steps | 2 de 920: a_game_of_chance: build_steps |
| Brynn | `traces/brynn-brogan.jsonl.gz` | 131 | 4 de 1882: brynn_high_ground: build_steps | 5 de 1186: bear_trap: build_steps |
| Cordelia | `traces/cordelia-brogan.jsonl.gz` | 69 | 4 de 507: broom_for_improvement: build_steps | 2 de 1095: bewitch: build_steps |
| Cutter | `traces/cutter-brogan.jsonl.gz` | 99 | 4 de 1035: brace_for_impact: build_steps | 2 de 1259: bombardment: build_steps |
| Dodger | `traces/dodger-brogan.jsonl.gz` | 184 | 4 de 3066: death_trap: build_steps | 5 de 1579: dark_ritual: build_steps |
| Emmitt | `traces/emmitt-brogan.jsonl.gz` | 121 | 4 de 1331: temporal_punch: build_steps | 2 de 1485: reverse_time: build_steps |
| Garrus | `traces/garrus-brogan.jsonl.gz` | 146 | 2 de 1631: chilling_howl: build_steps | 2 de 1768: angry_strike: build_steps |
| Gydion | `traces/gydion-brogan.jsonl.gz` | 84 | 4 de 643: elementary_abjuration: build_steps | 2 de 1210: cantrip: build_steps |
| Hanu | `traces/hanu-brogan.jsonl.gz` | 141 | 4 de 1824: helping_hand: build_steps | 2 de 1601: fight_and_flight: build_steps |
| Ignatia | `traces/ignatia-brogan.jsonl.gz` | 142 | 2 de 1466: chaos_bolt: build_steps | 2 de 1643: abrupt_combustion: build_steps |
| Min | `traces/min-brogan.jsonl.gz` | 138 | 2 de 1058: fast_as_lightning: build_steps | 2 de 2060: crane_stance: build_steps |
| Misa | `traces/misa-brogan.jsonl.gz` | 91 | 4 de 699: focus: build_steps | 2 de 1395: challenge_accepted: build_steps |
| Mortimer | `traces/mortimer-brogan.jsonl.gz` | 176 | 4 de 2112: corpse_slam: build_steps | 2 de 2057: awaken: build_steps |
| Mrak | `traces/mrak-brogan.jsonl.gz` | 152 | 2 de 1210: fissure: build_steps | 2 de 2594: boulder_rush: build_steps |
| NebKher | `traces/nebkher-brogan.jsonl.gz` | 142 | 4 de 1422: fleeting_image: build_steps | 5 de 1833: diabolical_laughter: build_steps |
| Razzle | `traces-pendentes/razzle-brogan.jsonl.gz` | 118 | (não lida pelo teste) | (não lida pelo teste) |
| Rowenna | `traces/rowenna-brogan.jsonl.gz` | 117 | 2 de 1540: code_of_chivalry: build_steps | 11 de 1262: code_of_chivalry: build_steps |
| Sabina | `traces/sabina-brogan.jsonl.gz` | 87 | 4 de 885: listen_up: build_steps | 2 de 1052: back_to_back: build_steps |
| Silverarrow | `traces/silverarrow-brogan.jsonl.gz` | 146 | 4 de 1444: grasping_roots: build_steps | 5 de 1784: disorient: build_steps |
| Snorri | `traces/snorri-brogan.jsonl.gz` | 105 | 17 de 1306: runic_dagger: build_steps | 5 de 1218: inscribe_the_runes: build_steps |
| Swift | `traces/swift-brogan.jsonl.gz` | 102 | 4 de 1091: reload: build_steps | 2 de 1305: bounce: build_steps |
| Takahide | `traces/takahide-brogan.jsonl.gz` | 99 | 4 de 963: come_to_aid: build_steps | 5 de 1222: bushido: build_steps |
| Tali | `traces/tali-brogan.jsonl.gz` | 86 | 2 de 972: commune_with_spirits: build_steps | 2 de 882: cold_snap: build_steps |
| Tigerclaw | `traces/tigerclaw-brogan.jsonl.gz` | 161 | 2 de 2170: blink_strike: build_steps | 2 de 1592: blend_into_shadows: build_steps |
| Trinkets | `traces/trinkets-brogan.jsonl.gz` | 123 | 4 de 1108: early_prototype: build_steps | 2 de 1582: disruptor_jolt: build_steps |
| Ursafar | `traces/ursafar-brogan.jsonl.gz` | 160 | 2 de 2553: claws_that_catch: build_steps | 2 de 1103: angry_roar: build_steps |
| Wasp | `traces/wasp-brogan.jsonl.gz` | 123 | 2 de 931: magnetic_dagger: build_steps | 2 de 2056: lift_up: build_steps |
| Whisper | `traces/whisper-brogan.jsonl.gz` | 177 | 2 de 3087: death_seeker: build_steps | 2 de 1406: crimson_trail: build_steps |
| Widget | `traces/widget-brogan.jsonl.gz` | 99 | 4 de 1043: diversionary_strike: build_steps | 2 de 1262: all_aboard: build_steps |
| Wuk | `traces/wuk-brogan.jsonl.gz` | 166 | 4 de 1318: mystic_saplings: build_steps | 2 de 2745: gifts_of_nature: build_steps |
| Xargatha | `traces/xargatha-brogan.jsonl.gz` | 113 | 2 de 666: cleave: build_steps | 11 de 1833: cleave: build_steps |

**Tempo de `cargo test --release --test trace`** (cpus 4-7,12-15, nice 19, mesmas condições antes e depois; 'finished in' do teste, sem a compilação): antes 4,1 / 4,4 / 5,4 s; depois 13,3 / 16,0 / 16,5 / 15,9 s. O teste ficou ~3,5 vezes mais lento (+11 s). O custo não está em jogar as partidas e sim em ler o JSON: as 60 partidas novas somam ~164 MB descomprimidos (cada decisão leva o resumo completo do estado) e o teste `initial_state_matches_the_reference`, que só carrega e confere a criação, sozinho leva 7,8 s. Por partida, ~0,18 s. Se for incômodo no ciclo dos devs: gravar só a semente 1 corta cerca de metade (~+5,5 s), e o dev pode regravar com mais sementes quando o herói estiver portado.

## 9. O que não foi feito e dúvidas

- **Números são piso.** A varredura lê nomes; efeitos que passam por funções do motor (`rules.py`, `effect_manager.py`, `validation_*.py`) só aparecem se o corpo de um passo ou filtro citar o enum. Ao portar, o dev encontra consultas que não estão aqui; a coluna 'Consulta no Python' da seção 4.4 é o ponto de partida.
- **'Existe no Rust' não é 'aceita todo argumento'.** `--hero` lista, por carta, os passos e filtros; o argumento exato (ex.: `MoveUnitStep(pass_through_obstacles)`) só se confere lendo o passo do Rust. A fusão de `MoveUnit` e `MoveUnitFull` da passada de padrões muda esses pontos.
- **Tamanhos são uma régua.** A fórmula da seção 3 pesa 150 linhas por mecânica própria; é uma estimativa relativa, não calibrada com horas de trabalho. A referência 1,0 é o `arien_effects.py` (558 linhas de código), que não pede peça nova de motor.
- **Heróis de teste.** Rogue e Knight ficaram fora dos lotes e sem partidas gravadas. O inventário (`inventario-do-motor.md`, pergunta 9) deixa em aberto se entram no Rust.
- **Cordelia** é playtest e está nos lotes e nas partidas; fora do pool padrão do servidor.
- **Visão por jogador.** Bain (`card_guess`), Cordelia (`card_reveal`) e Takahide (cartas viradas no baralho) mexem no que cada jogador enxerga. Isso é do servidor (`domain/views.py`), não das regras, e não entra nos lotes.
