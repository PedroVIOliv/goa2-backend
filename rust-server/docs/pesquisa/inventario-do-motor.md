# Inventário das funções do motor de referência

Ticket: `.scratch/motor-rust/issues/01-inventario-do-motor-de-referencia.md`.

**Fonte:** só o código do motor de referência, worktree `/var/www/html/goa2/goa2-backend.wt/ludoroo-ai`, commit `dc95744` (07/12/2026). Todo caminho abaixo é relativo a essa raiz; `arquivo:linha` aponta o trecho. Os docs do repositório (`docs/CODEBASE_MAP.md` e afins) foram usados só como pista e conferidos no código; o `CODEBASE_MAP.md` está desatualizado (fala em "steps.py, ~3700 linhas, 50+ classes", `docs/CODEBASE_MAP.md:241`; hoje são 137 classes em 11 arquivos).

**Como medi:** `grep`, `wc -l` e uma leitura de AST dos 34 arquivos de efeito. Nenhum teste foi rodado. Tamanhos em **linhas físicas** (com comentários e docstrings), não em linhas do `cloc`.

**Legenda de "quem usa":** **M** = o próprio motor; **E** = arquivos de efeito; **S** = servidor ao vivo (`src/goa2/server`); **B** = bot (`src/automata`); **F** = ferramentas e scripts de linha de comando; **T** = testes.

**Legenda das propostas** (em termos leigos):
- **fica igual**: o mesmo comportamento e o mesmo nome ou formato visto de fora. Quem conhece o Python reconhece na hora.
- **muda de forma**: o mesmo comportamento, feito de outro jeito por dentro (em geral para ficar rápido).
- **deixa de existir**: o Rust não precisa disso; a justificativa diz por quê.

## Resumo

1. O motor é um **interpretador de pilha de passos**. Cada carta, quando resolvida, vira uma lista de passos; o laço `process_stack` (`src/goa2/engine/handler.py:48`) tira o passo do topo, executa, empilha os passos novos que ele gerar e para quando um passo pede decisão a um jogador. A decisão volta por `submit_input` (`handler.py:26`), que grava a resposta no próprio passo, e o passo é executado de novo do começo, agora com a resposta.
2. Há **137 tipos concretos de passo** em 11 arquivos (13.370 linhas). O enum `StepType` tem 139 valores: 1 é a base genérica, 2 estão mortos (`CREATE_MODIFIER`, `DRAW_CARD`, sem classe) e 1 é apelido (`may_repeat_once` aponta para `MayRepeatNTimesStep`, `src/goa2/engine/step_types.py:122`). Os efeitos usam ~100 deles; 32 só o motor usa.
3. **53 filtros** em 5 arquivos (2.895 linhas) escolhem candidatos para as seleções; a validação (`ValidationService`, 1.158 linhas) responde "X pode fazer Y em Z?".
4. **580 efeitos de carta + 22 magias** (Gydion) em 34 arquivos `*_effects.py` (27.678 linhas), para **32 heróis do jogo + Cordelia (em playtest) + 2 de teste** (Knight, Rogue). Um efeito é uma classe Python registrada por decorador; quase todos só montam uma lista de passos e filtros (82% não leem o estado ao montar).
5. Os dados dos heróis (604 cartas mais as 22 magias) estão em código Python (10.948 linhas); os 6 mapas, em JSON.
6. O **único sorteio do motor é na criação da partida** (moeda de desempate e ordem das minas), com o gerador do Python (`random.Random`). Partida gravada = semente + lista de decisões (replay); reconstruir exige o mesmo sorteio.
7. Há **versionamento de regras**: 12 versões, ~25 pontos no código que escolhem a regra velha ou a nova conforme a versão da partida (`src/goa2/domain/rules_version.py`).
8. O estado é copiado por **pelo menos 7 caminhos diferentes** (cópia profunda com tabuleiro compartilhado, JSON para "desfazer", `pickle` entre processos, cópia de passos ao construí-los...).
9. O servidor usa uma API estreita (`GameSetup.create_game`, `GameSession`, `build_view`, persistência, replay). O **bot entra fundo**: copia o estado, olha o tipo do passo no topo da pilha, chama regras e filtros soltos e **lê a receita das cartas** (os passos e filtros que um efeito monta) para pontuar jogadas.
10. O motor **ensaia escolhas numa cópia do jogo** para montar o menu (`src/goa2/engine/probe.py`): ataque, habilidade, modo de "escolha um" ou magia cujo primeiro passo obrigatório não tem candidato não é oferecido. Isso é regra do motor, não só do bot, e depende de uma profundidade de ensaio guardada fora do estado.

## Tabelas por área

### 1. Regras e fases

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| Fases: planejamento → revelação → resolução → limpeza → subir de nível → fim (`GamePhase`, 7 valores) | `src/goa2/engine/phases.py`; `src/goa2/domain/models/enums.py:104` | 533 linhas | M; S e B via `GameSession`; B chama `commit_card`/`uncommit_card` direto na determinização (`src/automata/runtime/determinize.py:22`); T | fica igual (regra); muda de forma (código) | É regra pura. As funções (`commit_card` `phases.py:29`, `pass_turn` :99, `uncommit_card` :126, `finish_planning` :171, `start_revelation_phase` :222, `start_resolution_phase` :273, `resolve_next_action` :372, `end_turn` :471, `start_end_phase` :527) viram funções Rust com o mesmo nome. |
| Funções de regra soltas: alcance de movimento, caminho válido, imunidade, alvo válido, viagem rápida, caminho com minas, ilusão | `src/goa2/engine/rules.py` | 657 linhas | M, E; B (`heuristic_agent.py:36`, `search/public_consequence.py:13`) | fica igual | O bot chama direto (`find_reachable_hexes`, `validate_target`, `is_immune_to_actor`, `get_safe_zones_for_fast_travel`, `can_perform_action_on_card`); precisam continuar expostas ao bot no Rust. |
| Valores calculados (ataque, defesa, alcance... com itens, auras e efeitos) | `src/goa2/engine/stats.py` | 492 linhas | M; E (todo efeito recebe `CardStats`, `src/goa2/engine/effects.py:153`); B (`get_computed_stat`, `compute_card_stats`) | fica igual | Regra; o bot depende. |
| Efeitos ativos no tabuleiro (29 tipos, 4 durações) e seu ciclo: criar, ativar, expirar, cancelar | `src/goa2/engine/effect_manager.py`; `src/goa2/domain/models/effect.py` | 430 + 320 linhas | M, E, B | fica igual (regra); muda de forma (dados) | `ActiveEffect` é um registro achatado com ~45 campos opcionais (`effect.py:184`), cada tipo usando poucos. No Rust pode virar um registro por tipo; o comportamento fica. |
| Topologia: distância, vizinhança e linha reta, respeitando efeitos que partem o mapa | `src/goa2/engine/topology.py`; `src/goa2/domain/hex.py`; `src/goa2/domain/board.py` | 564 + 281 + 152 linhas | M, E (filtros); B (`get_topology_service`) | fica igual; muda de forma | O tabuleiro é fixo depois da criação (`session.py:190`); vizinhanças podem ser tabelas pré-calculadas. |
| Lógica de faixa (lane): empurrão de onda, zonas, contagem de inimigos | `src/goa2/engine/map_logic.py` | 207 linhas | M; B (`zones_between`) | fica igual | Regra. |
| Heróis com várias peças (Razzle) | `src/goa2/engine/hero_pieces.py`; `src/goa2/engine/steps/pieces.py` | 45 + 555 linhas | M, E | fica igual | Regra. |
| Criação da partida: mapa, contadores, fichas, lacaios iniciais, moeda | `src/goa2/engine/setup.py` (`create_game` :81) | 365 linhas | S (`routes_games.py:105`, `routes_draft.py`), B (`harness/game_runner.py`), F, T | fica igual (regra); ver sorteio na área 11 | Precisa produzir o mesmo estado inicial para a mesma semente, senão replays não refazem. |
| Posições iniciais (escolher casa ou trocar com aliado antes do jogo) | `src/goa2/engine/starting_positions.py` | 193 linhas | S (`ws.py:510`), replay (`replay.py:770`); B **não usa** | fica igual | Regra de pré-jogo; o id de pedido sai de `uuid4` (`starting_positions.py:159`) e vira contador (área "Fatos"). |
| Intervenções por consenso ("overrides": 19 operações, de mover peça a abortar ação) | `src/goa2/engine/overrides.py` | 820 linhas | S (`routes_overrides.py`, `ws.py:718`), replay (`replay.py:821`) | fica igual, se o servidor passar a usar o Rust | Ferramenta de mesa, não regra. O bot não usa. |
| Relógio de partida (banco de tempo) | `src/goa2/domain/time_control.py`; `src/goa2/server/time_control.py` | 451 + 844 linhas | S; o motor só carrega no estado (`state.py:87`) e o devolve intacto no "desfazer" (`session.py:165`) | muda de forma | Nenhuma regra lê o relógio (só `setup.py` o cria). No Rust ele sai do estado do motor e fica com o servidor. |

### 2. Pilha de passos

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| Interpretador: `process_stack` (com `stop_before_step`), `submit_input`, `push_steps`, limpeza depois de aborto, troca de quem responde (controle do Hanu) | `src/goa2/engine/handler.py` | 248 linhas | M; S e B via `GameSession`; T (1.383 chamadas a `process_stack` e 778 a `push_steps` em `tests/engine`) | muda de forma | O laço fica o mesmo (pilha, pular por chave, abortar, pedir decisão, limite de 1.000 passos `handler.py:55`). Por dentro, um `match` sobre uma lista fechada de passos em vez de objetos Python. |
| Base do passo: `GameStep` (tipo, id, resposta pendente, obrigatório, `active_if_key`/`skip_if_key`) e `StepResult` (terminou, pede decisão, passos novos, abortar, eventos) | `src/goa2/engine/steps/base.py` | 136 linhas | M, E | muda de forma | Mesmos campos e mesmo contrato. A cópia profunda automática de passos aninhados (`base.py:67`, `isolate_steps` :118) **deixa de existir**: no Rust um modelo de passos é um valor imutável e a cópia é explícita. |
| Registro e serialização dos passos e filtros (união por tipo, remendo dos campos em tempo de importação) | `src/goa2/engine/step_types.py` | 221 linhas | M (persistência, "desfazer") | deixa de existir | Existe porque o Pydantic não enxerga as subclasses sozinho (`step_types.py:158`). No Rust, a lista fechada de passos já sabe se gravar e ler (serde). |
| Os 137 passos, por família (tabela abaixo) | `src/goa2/engine/steps/*.py` | 13.370 linhas | M, E (~100 deles), B (lê alguns, ver área 10) | fica igual (nome e campos); muda de forma (código) | O mapa exige tradução quase mecânica de carta nova, "com os mesmos blocos e nomes de passos". |
| Contexto de execução: dicionário livre entre passos, com pilha de contextos para ações aninhadas | `state.execution_context` (`src/goa2/domain/state.py:111`); `push_action_context`/`restore_action_context` (`steps/phases.py:38`, :56) | — | M, E; S grava `rollback_frozen` (`server/bots.py:393`, `server/time_control.py:427`); B grava marcas próprias (`harness/game_runner.py:378`) | muda de forma | Valores de qualquer tipo sob ~580 nomes de chave escolhidos nos efeitos (área "Fatos"). No Rust, chaves viram números internos e valores um tipo fechado (id, casa, número, sim/não, lista). |

**Famílias de passos** (o nome do arquivo é a família; nomes sem o sufixo `Step`):

| Família | Arquivo | Linhas | Nº | Passos |
|---|---|---|---|---|
| Cartas, moedas e itens | `steps/cards.py` | 2.681 | 27 | SetCardInitiative, RestoreCardInitiative, DiscardCard, ResolvePreActionDiscard, ForceDiscard, ForceDiscardByColor, ForceDiscardOrDefeat, ResolveCardText, ResolveCard, SwapCard, SwapWithDeckCard, SwapItemCard, SwapResolvedCards, RetrieveCard, RetrieveUnresolvedCard, CountCards, GainCoins, LoseCoins, RevealHandCard, CheckSoloWin, GainItem, StealCoins, PerformPrimaryAction, PerformCardAction, ConvertCardToItem, ResolveUpgrades, RoundReset |
| Combate, derrota e renascimento | `steps/combat.py` | 2.318 | 17 | SnapshotAdjacentHeroes, AttackSequence, ResolveCombat, CheckTargetDefeated, RemoveUnit, DefeatUnit, CheckMinionProtection, RespawnHero, RespawnMinion, RespawnMinionAtHex, CheckLanePush, LanePush, MinionBattle, ReturnMinionToZone, SpendAdditionalLifeCounter, RestoreSpentLifeCounter, TriggerGameOver |
| Movimento e deslocamento | `steps/movement.py` | 1.982 | 17 | MoveUnit, MoveSequence, FastTravel, FastTravelUnit, FastTravelSequence, MinePathChoice, TriggerMine, ResolvePreActionMovement, ResolveTurnStartHex, PlaceUnit, SwapUnits, MoveTowardTarget, PushUnit, CoDirectionalDrag, DirectionalMoveUnits, ResolveDisplacement, ForceDefenseCardMovement |
| Fichas, torres, marcadores e runas | `steps/markers.py` | 1.136 | 12 | RemoveToken, PlaceToken, PlaceTokenBatch, PlaceTokensInLine, PlaceTokenTrail, OfferRockUltimate, PlaceTurret, RemoveTurret, MoveToken, PlaceMarker, RemoveMarker, PlaceRunes |
| Seleção e perguntas ao jogador | `steps/selection.py` | 1.258 | 9 | Select, MultiSelect, ChooseMinionRemoval, AskConfirmation, ResolveTieBreaker, GuessCardColor, ChooseCardColor, ChooseRune, RevealAndResolveGuess |
| Efeitos ativos e passivas | `steps/effects.py` | 863 | 9 | CreateEffect, ScheduleJourneyReturn, ScheduleActionControl, FinishedExpiringEffect, CancelEffects, CheckPassiveAbilities, OfferPassive, Laugh, MarkPassiveUsed |
| Fluxo de turno | `steps/phases.py` | 422 | 7 | FindNextActor, FinalizeHeroTurn, EndPhaseCleanup, EndPhase, AdvanceTurn, RestoreActionType, RestoreActionContext |
| Peças múltiplas | `steps/pieces.py` | 555 | 5 | ChooseActingPiece, SetActingPiece, SpawnHeroPiece, RazzleMirroredPush, RemoveHeroPiece |
| Reações e defesa | `steps/reactions.py` | 440 | 4 | ReactionWindow, ResolveDefenseText, ResolveOnBlockEffect, ConfirmResolution |
| Magias (Gydion) | `steps/spells.py` | 328 | 4 | CastSpell, WishSequence, PrepareSpellbook, RemovePreparedSpells |
| Lógica, contagem e repetição | `steps/utility.py` | 1.087 | 26 | LogMessage, FlipTieBreakerCoin, SetContextFlag, AddContextValue, SetActor, RecordTarget, RecordHex, CheckZoneChange, CheckDistance, ComputeDistance, MayRepeatNTimes, MayRepeatOnce, ValidateRepeat, CheckAdjacency, CountAdjacentEnemies, CheckUnitType, CombineBooleanContext, Count, CollectUnits, CheckContextCondition, CheckHeroDefeatedThisRound, CheckUnitFilters, CheckUnitOnBoard, ComputeHex, ForEach, ApplyAfterAttackCardText |

Os 32 passos que **nenhum efeito cita** (só o motor os empilha): AdvanceTurn, AskConfirmation, CancelEffects, CheckMinionProtection, ChooseActingPiece, ChooseMinionRemoval, ConfirmResolution, FastTravel, FastTravelUnit, FindNextActor, FinishedExpiringEffect, LanePush, LogMessage, MarkPassiveUsed, MinePathChoice, OfferPassive, ResolveCardText, ResolveDisplacement, ResolveOnBlockEffect, ResolvePreActionMovement, ResolveTieBreaker, ResolveUpgrades, RespawnHero, RespawnMinion, RestoreActionContext, RestoreActionType, RestoreCardInitiative, RetrieveUnresolvedCard, ReturnMinionToZone, RoundReset, TriggerGameOver, TriggerMine.

Os mais usados pelos efeitos (chamadas de construção, leitura de AST): Select 540, AttackSequence 169, CheckContextCondition 155, SetContextFlag 99, MoveUnit 90, CreateEffect 60, SwapUnits 39, RetrieveCard 38, ForceDiscard 34, MayRepeatOnce 28.

### 3. Filtros e validação

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| 53 filtros (`FilterType`, `enums.py:262`), cada um com `apply(candidato, estado, contexto)` e `bind` para avaliar muitos candidatos de uma vez (`filters_base.py:33`, :40) | `src/goa2/engine/filters_*.py` | 2.895 linhas | M (seleções, ataques, contagens, auras); E (os mais usados: Range 451, Team 260, UnitType 224, Obstacle 134); B (aplica `target_filters` direto, `heuristic_agent.py:472`) | fica igual (nome e semântica); muda de forma | Blocos de construção das cartas; o nome tem de ser o mesmo para a tradução ser mecânica. Por dentro, lista fechada como os passos. |
| Por arquivo | casas (`filters_hex.py`, 14: Obstacle, HexBatchCompletable, TokenRemovalCompletable, Terrain, AdjacentToTerrain, AdjacentToObstacles, Range, SpawnPoint, AdjacentSpawnPoint, BattleZone, SpawnPointTeam, HasEmptyNeighbor, MovementPath, FastTravelDestination); unidades (`filters_units.py`, 18: Team, UnitType, ContextIds, HeroPiece, CanRepeat, TokenType, MinionTypes, Adjacency, Immunity, UnitOnSpawnPoint, AdjacencyToContext, ExcludeIdentity, HasTurnStartPosition, RemainedInPlace, CanBePlacedByActor, CanBeMovedByActor, HasMarker, AdjacentToToken); geometria (`filters_geometry.py`, 13: LineBehindTarget, NotInStraightLine, InStraightLine, StraightLinePath, HasStraightLineDestination, FarthestEmptyAdjacent, SameDirectionFromOrigin, MaxEmptySpacesInLine, SpaceBehindEmpty, RelativeDistance, ClearLineOfSight, CoMoverValidHex, BetweenHexes); cartas (`filters_cards.py`, 5); compostos (`filters_composite.py`, 3: Or, And, CountMatch) | 869 / 584 / 843 / 153 / 163 linhas | — | — | — |
| Recuperação e gravação de filtros (revalidar, `dump_filters`, campos extras guardados para saves velhos) | `src/goa2/engine/filters_base.py:47`–:96 | ~50 linhas | M (persistência) | deixa de existir | Contorna a ordem de importação do Pydantic (`filters_base.py:83`). No Rust a gravação é derivada do tipo. |
| `ValidationService`: mover, ser movido, empurrado, trocado, posto, alvejado, agir, repetir, viajar; obstáculo para quem age; ficha atravessável; casa de terreno | `src/goa2/engine/validation*.py` (6 partes juntas por herança, `validation.py:14`) | 1.158 linhas | M (filtros e passos via `state.validator`, `state.py:301`); E | fica igual (função); muda de forma | Os mais chamados: `is_obstacle_for_actor` 25, `is_passable_token` 13. No Rust, funções soltas sobre o estado, sem o objeto guardado em cache global (`state.py:32`). |

### 4. Efeitos de carta

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| API do efeito (`CardEffect`): passos da ação primária, da defesa, do "se bloquear"; passivas (gatilho, usos por turno, opcional, quando oferecer, passos); auras de valor e de movimento; proibição de ação; "joga duas cartas" | `src/goa2/engine/effects.py:128`–:400 | 526 linhas | M (ao resolver carta: `steps/cards.py:682`, :1909, :2237); B (`heuristic_agent.py:1499` monta os passos para ler) | muda de forma | O motor sempre chama a versão pública (`get_steps`), que calcula os valores e carimba a carta de origem nos efeitos criados (`bind_effect_cards`, `effects.py:78`). Isso fica; a forma do efeito em Rust é o ticket 07. |
| Registro: decoradores `@register_effect("id")` e `@register_spell_effect("id")`, dois espaços de nome (carta e magia), recusa de id repetido | `effects.py:403`–:470 | ~70 linhas | M | muda de forma | No Python o registro acontece como efeito colateral de importar o arquivo, por dois carregadores diferentes (`src/goa2/bootstrap.py:9` e `src/automata/runtime/effects.py:16`). No Rust, uma tabela fixa montada na compilação: não há "esqueci de importar". Os ids (strings) ficam iguais, porque estão nos dados das cartas e nos saves. |
| Os 580 efeitos + 22 magias, por herói (tabela abaixo) | `src/goa2/scripts/*_effects.py` (34 arquivos, 679 classes) | 27.678 linhas | M, B | muda de forma (tradução quase mecânica) | Ver "como um efeito é escrito" abaixo. |
| Funções de herói usadas fora do arquivo do herói | `dodger_effects._actor_has_tide_of_darkness` usado pelo motor (`filters_hex.py:562`, :603, :633); `snorri_effects.active_runes` e `ursafar_effects.is_enraged` usados pelo bot | — | M, B | muda de forma | Dependência do motor para dentro de um arquivo de herói. No Rust, essas consultas vão para o módulo de regras comum. |
| Ultimates resolvidas no próprio motor pelo id | `over_the_top` (Brynn, `filters_hex.py:381`), `one_man_army` (`steps/cards.py:2670`), `wish` (`steps/spells.py:110`, :175); `chaos_incarnate` (Ignatia) e `rock_and_a_hard_place` (Mrak) não têm efeito registrado | — | M | fica igual | Explica por que Brynn, Ignatia e Mrak têm 17 efeitos e não 18. É regra; vai junto. |

**Como um efeito é escrito.** Uma classe herda de `CardEffect`, recebe `@register_effect("id")` e devolve, em `build_steps(state, hero, card, stats)`, uma lista de passos com filtros dentro. Exemplo: `noble_blade` (`src/goa2/scripts/arien_effects.py:81`) é `SelectStep` do alvo com `RangeFilter(max_range=1)` e `TeamFilter("ENEMY")`, um `SelectStep` opcional de unidade vizinha, um `SelectStep` de casa com `active_if_key`, um `MoveUnitStep` e o ataque. As decisões entre passos passam por chaves do contexto (`output_key="victim_id"`, depois `target_key="victim_id"`). Medidas da leitura de AST:
- 454 métodos de montagem (`build_steps` 409, `build_defense_steps` 21, `get_passive_steps` 17, `build_on_block_steps` 7); só 83 (18%) usam `state` e 102 (22%) têm `if`. **O resto é receita fixa a partir do herói, da carta e dos valores calculados.**
- Usam 96 tipos de passo e 50 dos 53 filtros diferentes. Nenhum arquivo de efeito define passo ou filtro próprio: todos os blocos estão no motor.
- 374 classes registradas herdam direto de `CardEffect`; as outras compartilham código entre tiers (`_ChargeAttackEffect` 6, `_SwapEffect` 5 e várias bases com 3).
- Passivas e auras são dados (`PassiveConfig`, `StatAura`, `MovementAura`, `effects.py:17`–:63), não passos.

**Efeitos por herói** (registros `@register_effect`, magias à parte; linhas do arquivo):

| Herói | Efeitos | Linhas | Herói | Efeitos | Linhas | Herói | Efeitos | Linhas |
|---|---|---|---|---|---|---|---|---|
| Arien | 18 | 738 | Hanu | 18 | 612 | Silverarrow | 18 | 740 |
| Bain | 18 | 835 | Ignatia | 17 | 949 | Snorri | 18 | 904 |
| Brogan | 18 | 900 | Min | 18 | 924 | Swift | 18 | 693 |
| Brynn | 17 | 703 | Misa | 18 | 723 | Takahide | 20 | 726 |
| Cordelia | 18 | 771 | Mortimer | 18 | 1.091 | Tali | 18 | 717 |
| Cutter | 18 | 744 | Mrak | 17 | 524 | Tigerclaw | 18 | 1.111 |
| Dodger | 18 | 954 | NebKher | 18 | 884 | Trinkets | 18 | 722 |
| Emmitt | 18 | 828 | Razzle | 18 | 614 | Ursafar | 18 | 1.182 |
| Garrus | 18 | 665 | Rogue (teste) | 3 | 108 | Wasp | 18 | 898 |
| Gydion | 2 + 22 magias | 883 | Rowenna | 18 | 1.073 | Whisper | 18 | 1.418 |
| | | | Sabina | 18 | 841 | Widget | 18 | 667 |
| | | | | | | Wuk | 18 | 805 |
| | | | | | | Xargatha | 18 | 731 |

Knight (teste) não tem arquivo de efeitos.

### 5. Dados dos heróis e mapas

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| Definição dos heróis: cartas (id, nome, tier, cor, iniciativa, ação primária e valor, ações secundárias, alcance, raio, item, `effect_id`, texto), ultimate, magias | `src/goa2/data/heroes/*.py`: 35 arquivos de herói + `__init__.py` + `registry.py` (o "38" do ticket conta também a pasta `__pycache__`) | 10.948 linhas; 604 `Card(...)` (32 heróis × 18, Takahide 20, Knight 3, Rogue 5) + 22 `SpellCard.define` (Gydion) | M (criação), S (lista de heróis, `routes_heroes.py`), B (`HeroRegistry`, vocabulário da rede), T | muda de forma | É dado, não regra. O Pedro continua escrevendo heróis em Python, então a fonte e o caminho até o Rust são uma pergunta em aberto (exportar para um arquivo neutro ou traduzir). Os ids das cartas ficam iguais. |
| Registro de heróis: estrelas de dificuldade, marca de "playtest" (Cordelia, `cordelia.py:317`), recusa de id de carta repetido entre heróis | `src/goa2/data/heroes/registry.py` | 141 linhas | S, B | fica igual | `HeroRegistry.get` devolve cópia profunda a cada chamada (`registry.py:107`); no Rust, consulta a dado imutável. |
| Heróis de teste Knight e Rogue | `knight.py`, `rogue.py`, `rogue_effects.py` | 64 + 97 + 108 linhas | T; o carregador do bot importa todos os heróis (`src/automata/runtime/effects.py:25`) e o `gen1_arena` conta "test fixtures included" (`src/automata/scripts/gen1_arena.py:140`); o servidor não os lista (`src/goa2/data/heroes/__init__.py` não os importa) | pergunta em aberto | Ficam no vocabulário da rede? |
| Mapas | `src/goa2/data/maps/*.json` (6: across_the_river, forgotten_island, magma_and_ice, narrow_passages, vexing_cliffs, vexing_cliffs_v2) + CSVs de origem | 20–38 KB cada | M via `load_map` (`src/goa2/engine/map_loader.py:92`, completa bordas e buracos), S (`map_paths.py`), B (`DEFAULT_MAP` = forgotten_island, `harness/game_runner.py:38`) | fica igual | O Rust lê os mesmos JSON. O completamento de bordas (`map_loader.py:19`) é regra de leitura e vai junto. |

### 6. Persistência e sessões

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| `GameSession`: `commit_card`, `pass_turn`, `uncommit_card`, `finish_planning`, `advance` (com `stop_before_step`), `rollback`; devolve `SessionResult` (tipo, pedido de decisão, fase, vencedor, eventos) | `src/goa2/engine/session.py` | 437 linhas | S (rotas e WebSocket); B (`runtime/driver.py`, `search/ismcts/engine.py`, `harness/game_runner.py`); replay | fica igual (API); muda de forma | É a porta principal do motor. Manter os mesmos nomes facilita trocar o motor no servidor e no bot. |
| "Desfazer" (rollback): foto do estado em JSON a cada pedido ao dono do turno, sem o tabuleiro; regras de quando a foto vale (decisão de outro jogador, revelação de oculto, timeout congelam) | `session.py:141`–:306 | ~170 linhas | S (botão desfazer); replay (registro `rollback`); B desliga a foto (`create_rollback_snapshots=False`) | fica igual (regra de quando pode); muda de forma (a foto) | A foto em JSON (`model_dump`, `session.py:192`) vira uma cópia do estado em memória, barata no Rust. As regras de segmento ficam, porque mudam o que o jogador pode fazer. |
| Salvar e carregar partida do servidor: JSON atômico com o **estado inteiro, inclusive a pilha de passos**, tokens dos jogadores, foto do desfazer, log de replay, bots | `src/goa2/engine/persistence.py` | 181 linhas | S (`registry.py` grava depois de cada mudança) | muda de forma | O formato é o do Pydantic, com nomes de classe Python. Se o Rust lerá saves do Python é pergunta em aberto. |
| Migrações de saves velhos (faixa única, filtros degradados, `InputResponse.from_legacy`, `cheat_gold`, `_resolve_legacy` no combate) | `state.py:337`, `board.py:67`, `input.py:335`, `replay.py:815`, `steps/combat.py:1406` | — | M, S | deixa de existir (se o Rust não ler saves velhos) | Servem para carregar arquivos de versões antigas do Python. |
| Religar referências depois de carregar: cartas do baralho compartilhadas com mão e descarte, fichas compartilhadas entre suprimento e registro, ocupação das casas | `state.py:412` (`unify_token_references`), :434 (`unify_card_references`), :491 (`rebuild_occupancy_cache`) | ~110 linhas | M | deixa de existir | No Python a mesma carta é um objeto em várias listas e o JSON perde isso. No Rust cada coisa existe uma vez e as listas guardam o número dela. |
| Registro de partidas do servidor, descarga de partidas paradas, processo separado para trabalho pesado | `src/goa2/server/registry.py`, `workers.py`, `bounded_compute.py` | 473 + 121 + 384 linhas | S | fica no servidor | Não é motor. O processo separado existe para fugir do GIL do Python (`workers.py:1`–:11); com motor Rust ele pode encolher. |

### 7. Replays

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| Log de replay (JSONL): cabeçalho com mapa, heróis, tipo, semente, moeda, versão de regras e commit do motor; uma linha por decisão (commit, uncommit, pass, input, rollback, override, timeout, posição inicial) mais telemetria de relógio | `src/goa2/server/replay.py:1`–:62 (formato), `ReplayRecorder` :168 | 868 linhas | S (todas as partidas), B (`gen1_arena.py:105` grava; `human_match_rate.py:45` lê) | fica igual (formato) | Decisões são independentes do motor: é o caminho natural para comparar Python e Rust e para levar partidas de um para o outro. |
| Refazer partida: `build_session_from_setup` (:428), `replay_game` (:478), `_apply_decision` (:753), voltar no tempo (`ov_rewind` refaz da semente, :507), cursor com cache (`ReplayCursor` :699), conferência no fim da partida (`verify_replay` :519) | `replay.py`; `routes_replays.py`; `share_bake.py` | — | S (visualizador, compartilhamento, consenso de voltar), F (`src/goa2/scripts/replay.py`), B | fica igual | Depende de o motor ser determinístico a partir da semente (área 11) e de respeitar a versão de regras (área 12). Custo hoje: ~18 ms por decisão no servidor (`share_bake.py:3`). |

### 8. Visões por jogador e informação oculta

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| `build_view(state, for_hero_id)`: estado visto por um jogador, com cartas viradas de outros escondidas, minas genéricas, palpite e revelação de carta, relógio | `src/goa2/domain/views.py:25` | 694 linhas | S (`ws.py:218`, mensagem `STATE_UPDATE`); B (`observation/projector.py:10`, a foto que vira entrada da rede) | fica igual (formato); muda de forma | O formato é o contrato com o frontend e com a tradução da rede. Quem monta (Rust ou Python a partir do estado exportado) depende de como o servidor usará o Rust. `reveal_all` só existe para o depurador de replay (`views.py:46`). |
| Filtro para o espectador: pedido de decisão por jogador, eventos sem metadados privados, minas sem tipo | `src/goa2/server/visibility.py` (`input_request_for_viewer` :32, `events_for_viewer` :216) | 269 linhas | S | fica igual | Contrato com o frontend. |
| Oculto dentro do estado: carta virada (`is_facedown` e os `current_*` mascarados, `card.py:106`), mina virada (`setup.py:245`), cartas reveladas para sempre (`public_revealed_cards`, `state.py:125`), palpite e revelação (`card_guess`, `card_reveal`), opção marcada `revealed_to_chooser` | `domain/models/card.py`, `state.py`, passos de seleção | — | M, S, B | fica igual | O motor guarda tudo (vê tudo); quem esconde é a visão. É regra que efeitos leiam só a face visível. |
| Conhecimento público das cartas de cada herói (cartas iniciais, reveladas, hipóteses de baralho) | `src/goa2/domain/card_knowledge.py` | 281 linhas | B (`heuristic_agent.py:22`; `runtime/determinize.py:13`, que sorteia as cartas escondidas dos outros) | fica igual | Parte quente do bot (a busca sorteia o oculto em cada simulação). |

### 9. Eventos para o frontend

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| `GameEvent` (tipo, autor, alvo, de, para, metadados) e 38 tipos (movimento, combate, efeitos, economia, cartas, magias, turno, minas, risada, moeda, runas) | `src/goa2/domain/events.py` | 88 linhas | S (animação via WebSocket, log por partida `game_logger.py`); B (`_play_out` soma o que aconteceu); **M: o ensaio usa "saiu algum evento?" como sinal de que a escolha fez algo** (`probe.py:101`) | fica igual | Contrato com o frontend e parte da regra do menu: os mesmos eventos têm de sair, na mesma ordem, pelo menos até a primeira decisão. |
| Pontos de emissão | 68 construções de `GameEvent(`: 66 nos passos e no `effect_manager`, 2 em `takahide_effects.py` | — | M | fica igual | Quase todo evento nasce num passo, o que ajuda a tradução. |
| Eventos coletados até de passos abortados (`handler.py:77`) e devolvidos no `SessionResult` | `handler.py`, `session.py:30` | — | S, B | fica igual | Comportamento observável. |

### 10. Ensaio de cartas (probe) e amigos

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| `choice_does_something(state, step, selection, worth_asking, floor)`: responde a escolha numa cópia e roda até a próxima decisão; falso só se a ação aborta antes de qualquer decisão e sem evento; teto de 500 passos (`probe.py:108`) | `src/goa2/engine/probe.py:59` | 114 linhas | **M**: menu de ação da carta (`steps/cards.py:833`), reexecutar a ação primária de uma carta (`PerformPrimaryActionStep`, :1887), executar a ação de outra carta (`PerformCardActionStep`, :2141), modos de "escolha um" (`steps/selection.py:419`), magias (`steps/spells.py:82`), "pode repetir" (`MayRepeatNTimesStep`, `steps/utility.py:415`) | fica igual (regra); muda de forma | Decide o que o jogador vê no menu, então faz parte das regras do motor de referência (diário do bot: "o motor deixou de oferecer ação sem efeito em 29/11", `docs/ia/bot-goa2-por-dentro.md:881`). No Rust a cópia fica barata. |
| Profundidade do ensaio (`probing()`) guardada numa variável de contexto do Python, fora do estado (`probe.py:28`) | `probe.py:45` | — | M | muda de forma | Os limites (`probing() <= 0`, `<= 1`, `<= 2` conforme o passo) mudam o menu dentro de ensaios aninhados. No Rust vira um parâmetro passado adiante. Copiar esses limites exatamente é pergunta em aberto. |
| Os "amigos" da regra de bolso, todos sobre cópia do estado: menu que o motor ofereceria para uma carta (`_engine_offered_actions` :1445, roda `ResolveCardStep` numa cópia), habilidade que não muda nada (`_skill_changes_nothing` :1828), jogar a ação até o fim (`_play_out` :1892), ensaiar defesa com texto (`_rehearse_defense` :1975), ensaiar upgrade jogando a rodada seguinte (`_upgrade_trial` :2085) | `src/automata/agents/heuristic_agent.py` | 2.275 linhas (o arquivo inteiro) | B (bot ao vivo, geração, busca) | muda de forma (vai junto com a parte quente do bot) | Usam `clone_state` do `probe.py`, `step.model_copy(deep=True).resolve(...)` e leitura da receita da carta: `AttackSequenceStep.target_filters`, `SelectStep.filters`, limite de `RangeFilter` (`heuristic_agent.py:1480`–:1700). Se no Rust a carta deixar de ser uma lista de passos legível, o bot precisa de outra forma de saber "qual o alcance e o alvo deste ataque". |

### 11. Draft, estatísticas, sorteio e sementes

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| Draft (sala, times, capitães, modos: banir e escolher em sequência, simples, caos) | `src/goa2/draft/*` + `server/routes_draft.py`, `draft_ws.py`, `draft_registry.py` | 551 + 604 linhas | S; B **não usa** | fica no servidor | É saguão, não regra de partida: termina em `GameSetup.create_game` (`routes_draft.py:115`). Sorteios sem semente (`routes_draft.py:301`, :347). Pela regra "toda escolha é estratégia", um dia o bot pode querer draftar; isso não exige o draft no motor. |
| Estatísticas da partida: log de texto e JSON por partida (`GameLogger`) e registro do resultado | `server/game_logger.py`, `server/result_logging.py` | 299 + 25 linhas | S | fica no servidor | Consome `SessionResult` e eventos. (Os valores calculados das cartas, também chamados de "stats", estão na área 1.) |
| Sorteio do motor: moeda de desempate `random.Random(seed).choice([RED, BLUE])` (`setup.py:187`) e ordem das minas `random.Random(f"goa2:mine-supply:{seed}").shuffle(...)` (`setup.py:236`) | `src/goa2/engine/setup.py` | — | M | muda de forma (mesmo resultado) | É o único sorteio das regras. Para o Rust dar a mesma partida com a mesma semente, ele precisa repetir o gerador do Python (Mersenne Twister, semeado por inteiro e por texto) e o algoritmo de `shuffle` e `choice`, ou o sorteio passa a ser gravado. Pergunta em aberto. |
| Semente: sem semente, vem do SHA-256 dos parâmetros (`setup.py:155`); o servidor usa `int(uuid4().hex, 16)`, **um inteiro de 128 bits** (`routes_games.py:102`); a geração do bot passa a sua (`game_runner.py:209`) | `setup.py`, `routes_games.py`, `routes_draft.py`, `harness/game_runner.py` | — | S, B | fica igual | O Rust precisa aceitar semente de 128 bits. |
| Sorteios fora do motor: escolha automática no fim do tempo (`SystemRandom`, `server/time_control.py:495`, gravada no replay como decisão); bot: busca `random.Random(cfg.seed)` (`search/ismcts/engine.py:2262`), determinização, fluxos SHA-256 por time na geração (`training/native_generation.py:394`) | — | — | S, B | fica no servidor (tempo); muda de forma (bot) | O replay grava o resultado do sorteio do tempo, então ele não precisa ser repetido. O do bot é do bot. |

### 12. Versão de regras

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| `rules_version` na partida (`state.py:78`, padrão 0 para saves antigos), `CURRENT_RULES_VERSION = 12` | `src/goa2/domain/rules_version.py` | 23 linhas | M, E, S (grava no replay e no draft), replay | fica igual, até a versão que se decidir suportar | Uma partida mantém a regra com que nasceu; refazer replay velho exige a regra velha (`rules_version.py:1`–:5). |
| Os 12 portões e onde estão (contagem de comparações): 1 reexecutar primária oferece troca (`cards.py`); 2 imunidade cobre o ataque inteiro (3: `rules.py`, `filters_units.py`, `effect_manager.py`); 3 Hurry Up (`cards.py`); 4 "se o alvo for derrotado" lê o log de derrota (4: Hanu, Tali, Ursafar); 5 casa vazia não é obstáculo (Dodger); 6 ficha não atravessa mina (`validation_terrain.py`); 7 "este turno" vale no fim do turno (`phases.py`); 8 pássaro das runas (Snorri); 9 Rolling Stone (`filters_geometry.py`); 10 ciclo de ação compartilhado (9: `movement.py`, `utility.py`, Bain, Min, Silverarrow, Tigerclaw, Razzle); 11 ficha bloqueia renascimento (`combat.py`); 12 âncora da carga é alvejável (`filters_composite.py`, regra do fork de 02/12) | 20 arquivos | ~25 portões | M, E | pergunta em aberto | Bot e geração só jogam a versão atual. Só o servidor (partidas em andamento e replays antigos) precisa das velhas. |

### 13. Pontos de entrada usados pelo servidor e pelo bot

| Quem | O que importa do motor | Proposta no Rust |
|---|---|---|
| Servidor | `GameSetup.create_game`; `GameSession` e `SessionResult`; `InputRequest`, `InputResponse`, `SKIP`, `selection_value`; `build_view` e `_build_board_view`; `planning_open_for_second_card`, `hero_can_play_two_cards`; `save_game`, `load_game`, `load_game_payload`, `delete_game_save`; `OVERRIDE_OPS`, `apply_override_decision`, `get_op`, `summarize_op`; `starting_positions.apply_position` e afins; `HeroRegistry`, `get_hero_difficulty_stars`; `register_all_effects`; `CURRENT_RULES_VERSION`; tipos (`GameState`, `GameEvent`, `Hex`, `HeroID`...). Mexe por fora em `execution_context["rollback_frozen"]` e em `session._rollback_snapshot` (privado; `server/bots.py:393`, `server/time_control.py:427`, `server/registry.py:239`) e usa `clone_state` do bot (`server/bots.py:526`). | fica igual nos nomes; os dois acessos "por fora" viram funções explícitas (`congelar_desfazer`, foto do desfazer para salvar). |
| Bot | Os mesmos de cima mais: `clone_state` (duas cópias iguais: `automata/runtime/clone.py:28` e `engine/probe.py:30`); `commit_card`/`uncommit_card` direto; `GameSession(..., create_rollback_snapshots=False)` com `stop_before_step`; tipo do passo no topo (`state.execution_stack[-1].type`, `search/ismcts/engine.py:1360`, :1594) e `step.should_skip`; `ResolveCardStep`, `AttackSequenceStep`, `SelectStep`, `MultiSelectStep`, `PerformPrimaryActionStep`, `SetContextFlagStep`, `push_action_context`; `CardEffectRegistry.get_for_card`; `RangeFilter`, `FastTravelDestinationFilter`, `is_attack_immune_to_actor`; `rules.*`, `stats.*` (incluindo o privado `_is_effect_active`), `topology`, `map_logic.zones_between`, `initiative_is_reversed`; `card_knowledge`; `build_view`; `server.replay` e `server.bot_factory` em scripts. | muda de forma: o bot quente vai para o Rust junto com o motor (mapa do projeto), então essas entradas viram chamadas internas. A lista acima é o que o motor Rust precisa oferecer ao bot. |

### 14. Ferramentas e testes

| Função | Arquivos | Tamanho | Quem usa | Proposta no Rust | Justificativa |
|---|---|---|---|---|---|
| Linha de comando: jogar no terminal, refazer replay, conferir itens de carta, demonstração, migrar compartilhamentos | `src/goa2/scripts/playtest.py`, `replay.py`, `check_card_items.py`, `demo_step_engine.py`, `migrate_shares.py` | 1.324 + 73 + 75 + 66 + 66 linhas | F (pessoas) | refazer só o `replay` (e talvez o `playtest`) | Ferramentas de depuração; as outras dependem do Python ou do servidor. |
| Conferência de velocidade e igualdade: mesmas partidas, mesmas sementes, impressão digital do estado final | `runs/scripts/engine_parity.py`, `runs/scripts/py_version_bench.py` | — | F | muda de forma | Semente da conferência de regras (ticket 08). Pede `PYTHONHASHSEED=0` (ver "Fatos"). |
| Testes | `tests/engine` 259 arquivos (82,7 mil linhas), `tests/automata` 116 (42,7 mil), `tests/server` 40 (12,2 mil), `tests/domain` 19 (4,3 mil), `tests/draft` 4 | 143 mil linhas | T | muda de forma | Os testes do motor montam estado à mão e empilham passos (`process_stack` 1.383×, `push_steps` 778×, `.resolve(state` 148×): testam o Python por dentro e não rodam contra o Rust. O executor de casos de efeito (`tests/engine/effects/runner.py`: roda a carta, espera tal pedido, escolhe tal opção) é um formato que pode ser compartilhado. |

## Fatos para o desenho Rust

### Cópias do estado (7 caminhos)

1. **Cópia profunda com tabuleiro compartilhado** (`copy.deepcopy(state, {id(board): board})` + dicionário de casas novo): `src/automata/runtime/clone.py:28` e uma **duplicata idêntica** em `src/goa2/engine/probe.py:30`. Usada pela busca (`search/ismcts/engine.py:2028`), determinização (`runtime/determinize.py:33`), bots do servidor (`server/bots.py:526`), ensaios do motor e da regra de bolso (5 lugares em `heuristic_agent.py`). Custo anotado: 1,4 ms depois das otimizações (`docs/ia/bot-goa2-por-dentro.md:658`); a cópia profunda ingênua custava ~3,9 ms (`clone.py:3`). Ela só é segura porque as casas são trocadas por cópia quando a ocupação muda, nunca alteradas no lugar (`state.py:509`).
2. **Cópia de um passo** `step.model_copy(deep=True)` para ensaiar (`probe.py:77`, `heuristic_agent.py:1842`).
3. **Foto JSON** do "desfazer" (`model_dump` + `model_validate`, `session.py:183`–:210) e da gravação (`persistence.py:58`, :110).
4. **`pickle`** do estado para os processos da busca em paralelo (`search/ismcts/root_parallel.py:72`, :141) e para o processo de trabalho pesado do servidor (~90 ms ida e volta, `server/workers.py:10`).
5. **Cópia de passos aninhados na construção** de todo passo (`base.py:67`, `isolate_steps` :118) e na expansão de modelos de repetição (`steps/utility.py:397`, :1005).
6. **Cópia por herói ao criar a partida** (`HeroRegistry.get`, `registry.py:107`).
7. **Cópias parciais com `model_copy(update=...)`** em passos e efeitos (`steps/effects.py:149`–:169, `steps/markers.py:590`, `steps/combat.py:234`, `steps/movement.py:232`, `effect_manager.py:106`).

Truques do Python para baratear a cópia, que **deixam de existir** no Rust: `Hex.__deepcopy__` devolve o próprio objeto (`hex.py:75`); `Card.__deepcopy__` é cópia rasa (`card.py:96`). No Rust, copiar o estado é copiar memória contígua, sem percorrer objetos.

### Dependência do Pydantic

- Todo passo, filtro, carta, unidade, efeito e o próprio `GameState` são modelos Pydantic: **cada passo criado durante o jogo passa por validação** (e pela cópia de aninhados). Atribuição não é validada (só `SpellCard` tem `validate_assignment`, `spell.py:31`), então mutação é escrita direta.
- A gravação depende de uniões montadas em tempo de importação e de remendos nos campos (`step_types.py:158`), com proteção para quem esquecer de dar tipo a um passo novo (`base.py:48`).
- 39 validadores e serializadores no motor e no domínio (`@model_validator`, `@field_validator`, `@field_serializer`), a maioria para ler saves antigos e para refazer referências compartilhadas.
- No Rust: tipos conferidos na compilação, gravação derivada (serde), nenhuma validação em tempo de jogo. A validação de entrada fica só na fronteira (resposta do jogador, arquivo carregado).

### Padrões de mutação

- Passos alteram o estado direto (`hero.gold += ...`, listas com `append`/`pop`) e alteram **a si mesmos**: o passo guarda resposta pendente, contadores e marcas (`base.py:68`–:75). O passo é ao mesmo tempo receita e máquina de estado.
- **A mesma carta é o mesmo objeto** no baralho, na mão, na pilha jogada e no descarte; a mesma ficha está no suprimento e no registro de entidades (`state.py:412`, :434). No Rust: cada carta existe uma vez e as listas guardam o número dela.
- A ocupação das casas é cache derivado das posições (`state.py:491`); as casas são trocadas por cópia para as cópias de busca compartilharem o resto (`state.py:509`).
- O contexto de execução é um dicionário livre: 63 chaves literais no motor e nos efeitos, ~580 nomes distintos passados por parâmetro `*_key=` nos efeitos, 23 constantes `*_KEY`. Valores de qualquer tipo.
- Os efeitos montam os passos **na hora em que a carta resolve**, com o estado e os valores do momento (`steps/cards.py:682`); 18% dos métodos de montagem leem o estado.

### Como uma decisão é pedida e retomada

1. `process_stack` tira o passo do topo; se `active_if_key`/`skip_if_key` mandarem pular, pula (`handler.py:71`).
2. O passo devolve `StepResult`. Com `requires_input`, o interpretador **devolve o passo à pilha**, fixa o id do pedido no passo (`pending_request_id`), troca quem responde se houver controle do Hanu (`handler.py:212`) e para, devolvendo o `InputRequest` (tipo entre 22 valores, opções com id, pode pular, pode desfazer, contexto; `input.py:48`, :154).
3. `submit_input` confere o id do pedido (com `InputResponse`) e grava `{"selection": ...}` no passo (`handler.py:26`).
4. Na próxima `advance`, o passo roda **de novo do começo**, recalcula as opções e confere a resposta; resposta inválida faz pedir de novo, não dá erro (`input.py:30`). Por isso cada decisão calcula as opções duas vezes. A oferta pode ser mais estreita que o aceito ("only the offer narrows", `steps/selection.py:422`), para replays antigos continuarem válidos.
5. `abort_action` descarta o resto da ação até um passo-fronteira (`ConfirmResolution`, `FinalizeHeroTurn`, combate pendente, ação aninhada de outro herói; `handler.py:106`–:209).
6. Os lances legais que o bot enxerga são as opções do pedido (`runtime/driver.py:390`).

Consequência para o Rust: não é preciso corrotina nem pausa no meio de função. O mesmo esquema serve: passo com estado, pilha, e "rodar de novo com a resposta".

### Determinismo

- **Ids aleatórios**: `step_id = str(id(object()))` (endereço de memória, `base.py:40`); id de pedido `uuid4` (`input.py:165`, `starting_positions.py:159`). A geração do bot reescreve tudo depois de cada lance para ficar estável (`harness/game_runner.py:191`). No Rust: contadores, e esse conserto **deixa de existir**.
- **Ordem de conjuntos**: as conferências de igualdade e as gerações rodam com `PYTHONHASHSEED=0` (`runs/scripts/engine_parity.py:8`, `runs/scripts/py_version_bench.py:7`, scripts `night_*.sh`), sinal de que a ordem de iteração de `set` pode vazar para resultados. Achei iterações sobre `set` no motor que parecem não afetar regra (`phases.py:331`, `effect_manager.py:284`, `steps/effects.py:512`, `steps/combat.py:1263`); o vazamento real pode estar no bot. Não localizado.
- **Estado global** fora do `GameState`: registros de efeitos e heróis (preenchidos ao importar), profundidade do ensaio (`probe.py:28`), `ValidationService` em cache (`state.py:32`), serviço de topologia único (`topology.py:470`), caches da regra de bolso (`heuristic_agent.py:1442`, :1475). No Rust: dados fixos ou parâmetros.
- Limites de segurança: 1.000 passos por `process_stack` (`handler.py:55`), 500 passos por ensaio (`probe.py:108`).
- 354 chamadas de log (`logger.info/debug/warning`) no motor e nos efeitos, várias no caminho quente. No Rust, log desligável sem custo.

### Custos anotados no código (não medidos por mim)

| O quê | Valor | Fonte |
|---|---|---|
| Mudança comum de partida no servidor | ~17 ms de motor | `server/workers.py:10` |
| Mandar o estado a outro processo e voltar | ~90 ms | `server/workers.py:10` |
| Refazer replay | ~18 ms por decisão | `server/share_bake.py:3` |
| Gravar save de ~210 KB | ~1,8 ms (antes ~10 ms) | `engine/persistence.py:72` |
| Copiar o estado para a busca | 1,4 ms (03/12) | `docs/ia/bot-goa2-por-dentro.md:658` |
| Ensaiar uma carta na decisão real | ~15 ms por carta | `docs/ia/bot-goa2-por-dentro.md:711` |

## Perguntas em aberto

1. **Saves do Python.** O Rust precisa abrir um save do servidor Python (JSON com a pilha de passos dentro, nomes de classe Python)? Alternativa mais simples: na troca, refazer cada partida em andamento a partir do replay (semente + decisões), que é independente do motor. Recomendo a segunda; aí as migrações de save velho deixam de existir.
2. **Versões de regra antigas.** Implementar os 12 portões (para refazer replays antigos e terminar partidas começadas antes de uma mudança) ou só a versão atual, aceitando que replays de versão antiga só abrem no Python? O bot e a geração só usam a atual.
3. **Sorteio da criação.** Para "mesma semente, mesma partida" entre Python e Rust, o Rust tem de copiar o gerador do Python (Mersenne Twister, semente inteira de até 128 bits e semente em texto para as minas, `choice` e `shuffle`). Outra saída: o cabeçalho do replay passar a gravar a moeda (já grava) e a ordem das minas. A primeira não muda nada no Python; a segunda muda o formato do replay.
4. **De onde vêm os dados dos heróis no Rust.** O Pedro segue escrevendo heróis em Python. Exportar as cartas para um arquivo neutro (JSON) lido pelos dois, ou traduzir à mão como os efeitos?
5. **Forma do efeito e o bot que lê cartas.** A regra de bolso lê a receita das cartas (filtros do ataque, alcance da primeira seleção). Se no Rust o efeito virar código compilado, o bot precisa de outra fonte dessa informação. Fica para o ticket 07, mas pesa na escolha.
6. **Profundidade do ensaio.** Os limites `probing() <= 0/1/2` e o teto de 500 passos mudam o menu dentro de ensaios aninhados. Copiar à risca (conferência fácil) ou definir uma regra mais limpa (vira diferença de regra a documentar)?
7. **Ordem de conjuntos.** Onde exatamente a ordem de `set` (dependente de `PYTHONHASHSEED`) muda resultado? Sem isso, a conferência de regras pode acusar diferença falsa. Precisa de uma investigação própria, provavelmente com correção no Python (ordenar).
8. **O servidor e o Rust.** Se o servidor continuar em Python chamando o Rust por uma ponte, visões, filtro de espectador, eventos, overrides, posições iniciais, relógio, persistência e replay podem ficar em Python lendo o estado exportado. Se o servidor também for para o Rust, tudo isso entra. A resposta decide metade das linhas "fica igual" acima.
9. **Knight, Rogue e Cordelia.** Os heróis de teste entram no Rust? O vocabulário da rede conta os 35 ("the 32 of the game, playtest Cordelia, test fixtures Knight and Rogue", `src/automata/models/shared_encoder/schema/vocabulary_v3.py:10`), mas a geração atual usa só os 32 (`docs/ia/bot-goa2-por-dentro.md:362`). O Rust precisa só dos ids (para o vocabulário) ou dos heróis inteiros?
10. **Draft e posições iniciais fora do bot.** O bot não escolhe posição inicial nem drafta. Pela regra "toda escolha é estratégia", isso entra no escopo do motor Rust (expor como decisão) ou fica para depois?
