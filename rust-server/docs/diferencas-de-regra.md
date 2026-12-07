# Diferenças de regra: Python original × motor de referência

**v1 · 07/12/2026**: primeira versão.

O motor Rust copia as regras do **motor de referência**, o Python da branch
`ludoroo-ai`. A referência é o **Python original** mais as nossas mudanças.
Este documento lista essas mudanças: como o Python original se comporta, o que
mudamos, por quê e em qual commit.

**O que conta como diferença**

- **De regra:** muda o que acontece no jogo.
- **De menu:** muda as opções oferecidas a um jogador. Exemplos: não oferecer
  um ataque sem alvo, nem um "repetir?" quando não há o que repetir.
- **Não contam:** mudanças estruturais, ganhos de velocidade com resultado
  idêntico e mudanças só do bot. Estão no [apêndice](#apêndice-commits-que-não-são-diferença-de-regra),
  uma linha por commit, para mostrar que nada ficou de fora.

**Versões comparadas**

- **Python original:** ref local `upstream/main` = `0f9f937`, um commit de
  01/11/2026. O último fetch do repositório original nesta máquina foi em
  28/11/2026, às 11h12. A ref não foi atualizada para esta pesquisa, então
  nada do que o Python original mudou depois disso está aqui.
- **Motor de referência:** `ludoroo-ai` em `dc95744`, de 07/12/2026, 10h18.
- **Ponto em comum:** o merge-base dos dois é o próprio `0f9f937`. Portanto a
  referência contém o Python original inteiro, mais 247 commits.
  - 40 desses commits tocam `src/goa2` (o motor e o servidor).
  - Os outros só tocam o bot (`src/automata`), os testes, a documentação e as
    dependências.
- **Tamanho:** o diff líquido em `src/goa2/engine`, `domain`, `scripts` e
  `data` tem 31 arquivos, com 1.072 linhas a mais e 217 a menos.
  `src/goa2/data` (as cartas) não mudou: nenhum texto ou número de carta é
  diferente.
- **Fontes:** só o histórico do git e o código dos dois lados. Cada afirmação
  traz o commit. O contexto das decisões vem de `docs/ia/bot-goa2-por-dentro.md`
  da referência, nas seções "Partidas avaliadas com você" e "Decisões do
  Jonathan".

## Resumo

| # | Diferença | Tipo | Tem versão de regra? | Commits |
|---|---|---|---|---|
| 1 | No empate de iniciativa dentro de um time, só os heróis empatados escolhem quem age | regra | não (fica no servidor) | `1e55629` |
| 2 | As investidas de Brogan, Garrus e Cutter precisam de um inimigo que a ação consiga afetar | regra | **sim, v12** | `0d262f7`, `19e59d9` |
| 3 | O NebKher ri sem que o jogo pergunte | regra | não | `e21bb26` |
| 4 | Ataque ou habilidade sem nada para escolher não aparece no menu | menu | não | `879a7d8` |
| 5 | Feitiço do Gydion que não faria nada não pode ser lançado | menu | não | `879a7d8`, `c6ecb50` |
| 6 | O jogo não pergunta "repetir?" quando não há o que repetir | menu | não | `7995d5f` |
| 7 | Modo de "escolha um" sem alvo não aparece | menu | não | `2e5a2da`, `07b9b0e` |
| 8 | Ataque reexecutado sem alvo: só a troca por Limpar aparece | menu | não | `8340c08` |
| 9 | Viagem rápida sem destino seguro também some do menu de carta executada | menu | não | `51cb4b1`, `e43162c`, `8340c08` |
| 10 | Ao renascer um lacaio na lane, uma pergunta refeita pede de novo o lacaio, não a casa | menu | não | `b38f921` |
| 11 | Quem copia uma carta do Gydion vê as magias preparadas ("regra A") | confirmação, o jogo não muda | não | `d7608ed`, `9e362bc` |
| 12 | A escolha do caminho das minas aceita a resposta como número | formato de resposta | não | `6b76f3d` |

Os itens 4 a 9 usam o mesmo mecanismo: o motor testa a opção numa cópia do
jogo antes de oferecê-la. Esse teste se chama aqui **ensaio** e tem uma seção
própria:
[O ensaio por dentro](#o-ensaio-por-dentro-detalhe-para-o-rust).

---

## 1. No empate de iniciativa dentro de um time, só os empatados escolhem

**Como é no Python original.**

- Quando heróis empatam na iniciativa, a moeda escolhe o time, se eles forem
  de times diferentes.
- Se esse time tem mais de um herói no empate, o motor pergunta ao time quem
  age primeiro. As opções são os heróis empatados.
- A pergunta vai para o time inteiro (`team:RED`), e o servidor aceita a
  resposta de qualquer herói desse time, mesmo de um que não está no empate.
- O bot de um herói empatado também esperava a resposta de qualquer humano do
  time.

**Como é na referência.**

- As opções continuam as mesmas: os heróis empatados.
- Só eles podem responder. O servidor recusa, com "não é sua vez", a resposta
  de um colega de time que está fora do empate.
- No bot, só os empatados contam como quem responde. Dois bots empatados
  decidem entre si, mesmo com um humano no time.

**Por quê.** Na 1ª partida avaliada (28/11), "no empate do mesmo time decidia
quem não estava empatado". Decisão do Jonathan, também de 28/11: "No empate do
mesmo time, decidem os empatados".

**Com o frontend da main.** O frontend `master` mostra a escolha para o time
inteiro, e o colega fora do empate recebe erro se clicar
(`docs/pesquisa/contrato-frontend.md`). Decisão do Jonathan em 07/12/2026: a
regra fica, e aceitamos esse defeito de tela, que não quebra o jogo.

**No código.**

- O passo do motor (`ResolveTieBreakerStep`, em `engine/steps/selection.py`)
  não mudou.
- A regra fica no servidor: `validate_tie_breaker_scope`, em
  `server/errors.py`. Ela é chamada nas duas entradas de resposta,
  `routes_games.py` e `ws.py`, e usa `tied_hero_ids`, de `domain/input.py`.
- No bot, a mudança está em `src/automata/runtime/driver.py`.

**Commits.** `1e55629`.

## 2. Investidas: o destino precisa de um inimigo que a ação consiga afetar

**As cartas**

- **Brogan** (ataques). Mad Dash: "Before the attack: Move 2 spaces in a
  straight line to a space adjacent to an enemy unit, then target that unit.
  (If you cannot make this move, you cannot attack.)". Bullrush faz o mesmo
  com 2 ou 3 casas, e Furious Charge com 2, 3 ou 4.
- **Garrus** (dentro do ataque). Blunt Force e Send Flying: "After the attack:
  You may move 1 space [Send Flying: up to 2] to a space adjacent to an enemy
  hero; if you do, push that hero 3 spaces, ignoring obstacles."
- **Cutter** (habilidades). Brace for Impact, Ramming Speed e Crashland: "Move
  3 [3 or 4; 3, 4 or 5] spaces in a straight line, ignoring obstacles, to a
  space adjacent to an enemy hero; that hero discards a card, if able."

**Como é no Python original.**

O motor lê "ao lado de um inimigo" como uma checagem de presença: qualquer
unidade inimiga conta, imune ou não. Contam, por exemplo, um lacaio pesado
protegido, um herói imune a ataques e um herói imune a toda ação inimiga.

Então a investida pode terminar ao lado de um inimigo que a parte seguinte da
carta (atacar, empurrar, fazer descartar) não consegue afetar, porque unidade
imune não pode ser alvo.

Essa leitura vem do item 1.4 da auditoria do Python original
(`docs/audit_claims_tracker.md`, resolvido em `a051b19`, de 21/07/2026). A
auditoria tirou o filtro de imunes de todas as checagens de presença, com base
nesta regra de `deterministic_rules.md`: "Effects that check for unit presence
(i.e. 'if you are adjacent to a minion') will count immune units". Segundo a
auditoria, isso substituiu uma leitura anterior do Cutter, em que o destino
precisava de um inimigo não imune.

**Como é na referência (versão de regras 12).**

Só conta como destino uma casa ao lado de um inimigo que a própria ação pode
afetar naquele momento. Isso depende do tipo de imunidade:

| Inimigo ao lado do destino | Brogan (ataque) | Garrus (empurrão, dentro do ataque) | Cutter (habilidade) |
|---|---|---|---|
| Sem imunidade | serve | serve | serve |
| Lacaio pesado protegido (imune) | não serve | não se aplica (só herói conta) | não se aplica (só herói conta) |
| Herói imune a toda ação inimiga | não serve | não serve | não serve |
| Herói imune só a ataques (Tigerclaw depois da Blend Into Shadows) | não serve | não serve | **serve** |

O que acontece em seguida:

- O pesado volta a servir quando perde a proteção. Isso está no teste
  `test_charge_lands_next_to_the_heavy_once_it_is_unsupported`, de `0d262f7`.
- Sem nenhum destino válido, o ataque do Brogan e a habilidade do Cutter nem
  aparecem no menu, por causa do ensaio (item 4).
- O deslocamento do Garrus é opcional ("you may"). Sem destino, ele é só
  pulado, e o ataque acontece normalmente.
- **Partidas criadas antes desta mudança (versão menor que 12) seguem a regra
  antiga**, para que replay e rewind continuem funcionando.

**Por quê.**

- Na revisão da 8ª partida (02/12, `a2ba34c5f9d7`), Mad Dash e Bullrush
  terminavam ao lado de um pesado imune ou do Tigerclaw imune a ataques.
- Decisão do Jonathan de 02/12: "Quem avança até um inimigo para agir sobre ele
  só pode parar ao lado de um inimigo que essa ação alcance, e isso depende da
  imunidade".
- O raciocínio: essas cartas não checam presença. O herói anda até o inimigo
  para agir sobre ele ("then target that unit", "push that hero", "that hero
  discards"), então o inimigo ao lado faz parte do alvo.
- É o contrário do item 1.4 da auditoria do Python original. Segundo o doc, o
  Jonathan já conversou com o Pedro sobre isso.

**No código.**

- A regra está em `charge_anchor_filter`, em `engine/filters_composite.py`:
  - abaixo da versão 12, devolve o filtro antigo de presença
    (`AdjacencyFilter`);
  - a partir dela, conta ao redor da casa as unidades inimigas que passam no
    `ImmunityFilter`, o filtro de alvo normal. Ele trata o pesado protegido, a
    imunidade a toda ação inimiga e, só quando a ação corrente é um ataque, a
    imunidade a ataques.
- Garrus e Cutter usam o filtro com `heroes_only=True`.
- O filtro é usado em `scripts/brogan_effects.py`, `garrus_effects.py` e
  `cutter_effects.py`.
- A constante é `CHARGE_ANCHOR_IS_TARGETABLE = 12`, em
  `domain/rules_version.py`.

**Commits.**

- `0d262f7`: Brogan. Cria a versão 12.
- `19e59d9`: Garrus e Cutter, com o filtro comum aos três.

## 3. O NebKher ri sem que o jogo pergunte

**As cartas**

- Diabolical Laughter: "Laugh diabolically; if you do, choose up to three
  times — • Swap with an Illusion token in radius. • Place an Illusion token in
  an adjacent space. • Swap two resolved cards of an enemy hero in radius,
  without canceling active effects."
- O passivo de nível 8: "Each time after you laugh diabolically as part of
  performing an action, all enemy heroes in radius discard a card, or are
  defeated."

**Como é no Python original.**

- O motor pergunta "Laugh diabolically?" ao herói que joga a carta, com as
  opções sim e não.
- Se ele responde não, nada acontece, e o resto da carta ("choose up to three
  times") é pulado.

**Como é na referência.**

- Quem joga a carta sempre ri, sem pergunta.
- O resto não muda: a risada é registrada, sai o evento `HERO_LAUGHED`, e o
  passivo de nível 8 dispara logo em seguida, antes do resto da carta.

**Por quê.**

- Recusar desperdiça a carta, e rir não custa nada.
- O bot ao vivo recusou duas vezes na partida `8ea6a1597695`.
- Decisão do Jonathan de 05/12: "a risada do NebKher fica automática (quem
  escolhe a habilidade ri; o sim/não é só sabor)".
- O doc da IA registra: "Vale só neste ramo (servidor de teste e geração); o
  jogo principal ainda pergunta."

**Atenção.** A mudança não tem versão de regra.

- O `LaughStep` manteve o campo `prompt` só para que os saves antigos ainda
  carreguem.
- Pela leitura do código (não testei), uma partida gravada antes, em que a
  pergunta da risada foi respondida, não refaz igual na referência: a resposta
  gravada iria para a pergunta seguinte.

**No código.** `LaughStep`, em `engine/steps/effects.py`.

**Commits.** `e21bb26`.

## 4. Ataque ou habilidade sem nada para escolher não aparece no menu

**Como é no Python original.**

- O menu da carta oferece Ataque e Habilidade sempre que nenhuma regra proíbe
  a ação (por exemplo, um efeito que impede habilidades). O motor não olha se
  existe alvo.
- Se o jogador escolhe um ataque sem alvo, a escolha obrigatória de alvo fica
  sem candidato e a ação é abortada. O turno termina sem nada acontecer, e a
  carta foi jogada à toa.

**Como é na referência.**

Antes de oferecer, o motor ensaia cada opção de Ataque e de Habilidade numa
cópia do jogo:

- **A opção some** quando, até a primeira decisão, a ação aborta por falta de
  candidato sem que nada tenha acontecido.
- **A opção fica no menu** se antes disso aparecer qualquer pergunta ou se algo
  acontecer. Exemplos de pergunta: um passivo "antes do ataque", um movimento
  antes do ataque, a escolha de qual peça age, um "escolha um".
- Andar, viagem rápida, limpar e segurar não passam pelo ensaio.

Isso vale em três lugares:

- no menu da carta do próprio turno;
- no menu de uma carta executada a partir de outra. Exemplo: a Mind Grip do
  NebKher, "Perform an action on the card in the previous turn slot of an
  enemy hero". Aqui, se nenhuma opção sobra, a ação para ali mesmo, também no
  jogo real;
- na escolha do feitiço do Gydion (item 5).

**Só a oferta muda:** uma resposta Ataque ou Habilidade já gravada continua
aceita, para que partidas antigas refaçam iguais.

**Por quê.**

- O commit diz: "The rules do not let a hero take an action whose first
  required choice is empty: an attack with no target, a spell with no target.
  The engine offered them anyway; choosing one ended the turn doing nothing,
  and for Gydion it also spent the spell."
- A mudança está registrada no doc da IA como "O motor deixou de oferecer ação
  sem efeito em 29/11".
- Por que um ensaio, e não uma leitura das cartas: "Card texts are too varied
  to read this statically".

**No código.**

- `engine/probe.py`, um arquivo novo, com a função `choice_does_something`.
- `ResolveCardStep` e `PerformCardActionStep`, em `engine/steps/cards.py`.

**Commits.** `879a7d8`.

## 5. Feitiço do Gydion que não faria nada não pode ser lançado

As cartas de escola de magia dizem, por exemplo: "Choose and cast one spell in
the spellbook — • 'Find Familiar' • 'Dimension Door' • 'Cloud Kill'".

**Como é no Python original.**

- A carta de escola lista todas as magias preparadas que ela permite.
- A magia escolhida sai do livro (é gasta) antes de sua ação ser feita. Uma
  magia de ataque sem alvo é gasta sem efeito.
- Sem nenhuma magia permitida preparada (a primeira rodada do Gydion), a
  habilidade da carta de escola aparece e não lança nada.

**Como é na referência.**

- A lista só traz as magias que, ensaiadas, fazem alguma coisa além de segurar
  ou limpar. Uma magia de ataque sem alvo não aparece, nem uma magia cujo menu
  só ofereceria segurar e limpar.
- Se nenhuma magia sobra, a ação para. Por isso o ensaio do menu da carta
  esconde a habilidade de escola nesse caso.
- Sem magia permitida preparada, a habilidade de escola não aparece no menu.
  Uma resposta Habilidade já gravada ainda resolve, sem lançar nada (`c6ecb50`).
- Só a oferta muda: com uma resposta pendente, qualquer magia elegível é
  aceita.

**Por quê.**

- Com `879a7d8`, a magia deixa de ser gasta à toa.
- O ajuste de `c6ecb50` veio de uma auditoria de 10 partidas gravadas, com
  1.622 escolhas de carta. Nessa auditoria, as cartas jogadas com a ação mal
  avaliada caíram de 120 para 12.

**No código.** `CastSpellStep` e `_spell_does_more`, em
`engine/steps/spells.py`.

**Commits.** `879a7d8`, `c6ecb50`.

## 6. O jogo não pergunta "repetir?" quando não há o que repetir

Exemplo, a Cleave da Xargatha: "Target a unit adjacent to you. After the
attack: May repeat once on a different enemy hero."

**Como é no Python original.**

- Sempre que nenhuma regra impede a repetição, o motor pergunta "Repeat
  action?", com sim e não.
- Isso acontece mesmo quando a repetição não tem alvo. Se o jogador diz sim, a
  repetição aborta sem efeito.

**Como é na referência.**

- O motor ensaia o "sim". Se a repetição não teria nada para escolher, o passo
  termina sem perguntar, o mesmo que recusar.
- Repetições obrigatórias, que não perguntam, não mudaram.

**Por quê.** A Cleave perguntava "repetir?" depois que o lacaio caiu, mas o
único outro herói ao lado era o Tigerclaw, imune a ataques pela Blend into
Shadows. O doc da IA registra: "O defeito vinha de antes do nosso trabalho."

**Atenção.** A mudança tira uma pergunta e não tem versão de regra (veja os
[pontos para decisão](#pontos-que-pedem-decisão)).

**No código.** `MayRepeatNTimesStep`, em `engine/steps/utility.py`.

**Commits.** `7995d5f`.

## 7. Modo de "escolha um" sem alvo não aparece

São as cartas "Choose one — • … • …", que o motor trata como uma escolha de
número com rótulos. Exemplos: Tree Slam e Trample do Wuk, Reload! da Swift,
Throwing Axe, Rapid Redeployment do Trinkets.

**Como é no Python original.**

- Todos os modos permitidos pelos filtros são oferecidos.
- Um modo sem alvo, quando escolhido, termina a ação sem nada.

**Como é na referência.**

- **No jogo real**, quando há 2 ou mais modos, cada modo é ensaiado. O ensaio
  inclui os passos que já estavam empilhados depois da escolha, porque é ali
  que ficam os modos.
- Saem os modos que parariam por falta de alvo antes de qualquer coisa
  acontecer.
- Se nenhum modo serve, todos são oferecidos, como antes.
- **Durante o ensaio do menu da carta**, um "escolha um" sem nenhum modo útil
  aborta. Assim o próprio ataque ou habilidade não aparece no menu
  (`07b9b0e`).
- Só a oferta muda: uma resposta ainda é conferida contra todos os modos.

**Por quê.**

- Na 6ª partida (01/12, `4d817e4bae3c`), Tree Slam, Reload! e Trample sempre
  caíam na última opção, que não fazia nada.
- Na 7ª partida (01/12, `e964b471ba5d`), o Tree Slam sem nenhum modo com alvo
  desperdiçou 4 turnos: R3T2, R4T1, R5T2 e R6T1.

**No código.** `SelectStep`, em `engine/steps/selection.py` (o ramo
`TargetType.NUMBER` com `number_labels`). O parâmetro `floor=0` vem de
`engine/probe.py`.

**Commits.** `2e5a2da`, `07b9b0e`. O commit `b5394b0` só ganha velocidade:
dentro de um ensaio, o motor para no primeiro modo útil.

## 8. Ataque reexecutado sem alvo: só a troca por Limpar aparece

Exemplo, a Reload! da Swift: "Choose one — • Perform the primary action of
your rightmost resolved card. • Defeat a minion adjacent to you."

**Como é no Python original.**

- Desde a versão de regras 1 (`dd6f7a8`, do próprio Python original),
  reexecutar a ação primária de Movimento ou de Ataque oferece a troca, como
  num turno normal: Movimento pode virar Viagem rápida, e Ataque pode virar
  Limpar.
- O menu mostra "Primary: ATTACK" e "Replacement: CLEAR", mesmo quando o ataque
  copiado não tem alvo. Escolher ATTACK, nesse caso, não faz nada.

**Como é na referência.**

- Se o ensaio mostra que o ataque não tem alvo, só a troca por Limpar é
  oferecida.
- Sem troca possível (versão 0, Limpar proibido ou nada para limpar), não há
  menu, e o ataque é feito direto, como antes.
- Uma resposta ATTACK já gravada ainda é aceita.

**Por quê.** Na 9ª partida (02/12, `463973bfcabd`), a Swift repetiu sem alvo o
Snipe (R2T2) e a Prepared Shot (R3T2) e perdeu o turno.

**No código.** `PerformPrimaryActionStep`, em `engine/steps/cards.py`.

**Commits.** `8340c08`.

## 9. Viagem rápida sem destino seguro também some do menu de carta executada

**Como é no Python original.**

- O menu da carta do próprio turno já escondia a viagem rápida quando não há
  zona segura para onde ir (`_fast_travel_has_safe_zone`).
- O menu de uma carta executada a partir de outra, que inclui o feitiço
  lançado, não fazia essa checagem. Ele oferecia a viagem rápida mesmo sem
  destino seguro, e escolhê-la terminava o turno sem mover o herói.

**Como é na referência.**

- A mesma checagem do menu da carta do turno passa a valer também aqui.
- Só a oferta muda: uma resposta já gravada continua aceita (`e43162c`). A
  primeira versão, `51cb4b1`, apertava também a conferência das respostas e
  quebrou o rewind da partida `a2ba34c5f9d7`.
- Neste mesmo menu, uma resposta recusada faz o motor pedir de novo o menu já
  filtrado. Antes, ele pedia a lista completa (`8340c08`).

**Por quê.** Na 8ª partida (02/12, `a2ba34c5f9d7`), a Expeditious Retreat do
Gydion terminou um turno sem mover o herói.

**No código.** `PerformCardActionStep.is_action_available`, em
`engine/steps/cards.py`.

**Commits.** `51cb4b1` (só a parte do motor), `e43162c`, `8340c08`.

## 10. Ao renascer um lacaio na lane, uma pergunta refeita pede de novo o lacaio

Algumas cartas renascem um lacaio numa casa da lane, como a Create Undead do
Gydion e a Necromancy/Necromastery do Dodger. O motor pergunta em duas etapas:
primeiro a casa, depois o tipo de lacaio, quando mais de um serve.

**Como é no Python original.**

- Pode acontecer de o passo ser resolvido de novo depois que a casa foi
  escolhida, mas antes de o jogador escolher o lacaio. Isso ocorre num
  rollback ou quando a busca do bot recoloca a pergunta pendente numa cópia.
- Nesse caso, o motor volta a oferecer as casas.
- Pela leitura do código: como a casa escolhida continua guardada, uma nova
  resposta de casa não é aceita, e o motor pede a casa de novo.
- Na busca do bot, isso derrubava a partida (`RootMismatchError`, no
  renascimento do Gydion, seed 69 da g0).

**Como é na referência.**

- O motor pede de novo o lacaio, se ainda há mais de um que serve.
- Se não há, esquece a casa e volta à escolha de casas.
- Numa partida corrida, sem pergunta refeita, nada muda.

**No código.** `RespawnMinionAtHexStep._resolve_lane_bound`, em
`engine/steps/combat.py`.

**Commits.** `b38f921`.

## 11. Quem copia uma carta do Gydion vê as magias preparadas ("regra A")

**Como é no Python original.**

- A visão do jogo esconde dos outros jogadores quais magias o Gydion preparou.
  Ela mostra só quantas são.
- Mas quando outro herói copia uma carta do Gydion que lança ou remove magias
  preparadas, o pedido de escolha lista a esse herói as magias, por id e por
  nome. Um exemplo é o NebKher copiando a Find Familiar ("remove up to three
  other prepared spells").

**Como é na referência.**

- O jogo é o mesmo: quem copia vê as magias e escolhe. É a "opção A", decidida
  pelo Jonathan em 06/12.
- A única mudança é uma marca nas opções, `metadata.revealed_to_chooser = true`,
  que diz que essa revelação é intencional.
- O codificador do bot só aceita carta escondida quando ela vem com essa
  marca. Qualquer outra carta escondida continua barrada.

**Por quê.**

- Sem a marca, o codificador do bot recusava a carta escondida, de propósito,
  para não vazar informação.
- Por isso 37 das primeiras ~6.650 partidas da h3 eram puladas.
- O Jonathan decidiu que quem copia vê as magias, em vez de escolher às cegas.

**Para o Rust.** Mostrar as magias a quem copia e pôr a marca.

**No código.** `_revealed_spell_options`, em `engine/steps/spells.py`, usado
por `CastSpellStep` e por `RemovePreparedSpellsStep`.

**Commits.**

- `d7608ed`: a Find Familiar copiada.
- `9e362bc`: lançar uma magia copiada.

## 12. A escolha do caminho das minas aceita a resposta como número

Isto não é uma diferença de regra: as opções e o resultado são os mesmos. Mas
é uma diferença no que o motor aceita como resposta, e o Rust precisa saber.

**Como é no Python original.**

- Na escolha do caminho pelas minas da Min, as opções têm ids "0", "1", e
  assim por diante.
- O motor compara a resposta com esse texto. Uma resposta com o número inteiro
  0 não é reconhecida, e a pergunta se repete.
- Os bots respondem com o inteiro, porque `selection_value()` converte ids
  numéricos em inteiros. Na busca, a pergunta se repetiu 256 vezes e a partida
  abortou.

**Como é na referência.** O motor converte a resposta em texto antes de
comparar. Para um cliente que já manda texto, nada muda.

**No código.** `MinePathChoiceStep`, em `engine/steps/movement.py`.

**Commits.** `6b76f3d`.

---

## O ensaio por dentro (detalhe para o Rust)

Os itens 4 a 9 dependem do ensaio (`choice_does_something`, em
`engine/probe.py`, criado em `879a7d8`). Ele aproxima a regra "não se pode
fazer uma ação cuja primeira escolha obrigatória está vazia". Para a
conferência de regras, o Rust precisa reproduzi-lo nos mesmos casos de borda.

**O que o ensaio faz**

1. Copia o estado do jogo. As casas do tabuleiro são compartilhadas, e só a
   ocupação é copiada.
2. Na cópia, responde a pergunta em teste com a opção testada.
3. Roda os passos que essa resposta empilha. Com `floor=0`, roda também os que
   já estavam empilhados abaixo; isso é usado no "escolha um".
4. Decide assim:
   - **"não faz nada"** (a opção sai): a ação abortou por uma escolha
     obrigatória sem candidato, antes de qualquer pergunta e sem nenhum evento;
   - **"faz algo"**: apareceu uma pergunta. No feitiço, a pergunta só conta se
     tiver uma opção além de segurar e limpar;
   - **"faz algo"**: um passo seguinte gerou um evento;
   - **"faz algo"**: a pilha voltou ao ponto de partida sem abortar;
   - **"faz algo"**: passaram 500 passos sem decisão.

Dois detalhes de execução:

- Os eventos do próprio passo testado não contam (por exemplo, o evento
  "feitiço lançado" de `CastSpellStep`). Só contam os eventos dos passos
  seguintes.
- Passos cuja condição é falsa são pulados.

**Profundidade.** Um ensaio pode conter outros. Por exemplo, o menu testa o
ataque, o ataque chega a um "escolha um", e o "escolha um" testa seus modos.
Cada lugar só ensaia até uma profundidade, em que 0 é o jogo real:

| Onde | Passo no código | Ensaia até a profundidade | Se nenhuma opção sobra |
|---|---|---|---|
| Menu da carta do turno | `ResolveCardStep` | 0 | as outras ações (andar, segurar etc.) continuam |
| Ataque reexecutado com troca por Limpar | `PerformPrimaryActionStep` | 0 | só Limpar |
| Menu de carta executada ou de feitiço lançado | `PerformCardActionStep` | 2 | a ação aborta |
| Escolha da magia | `CastSpellStep` | 1 | a ação aborta |
| Escola sem magia permitida preparada | `CastSpellStep` | só dentro de ensaio (1 ou mais) | aborta no ensaio; no jogo real termina sem lançar |
| "Repetir?" | `MayRepeatNTimesStep` | 1 | não pergunta e não repete |
| "Escolha um" com 2 ou mais modos | `SelectStep` (número com rótulos) | 2 | no jogo real, oferece todos; dentro de ensaio, aborta |

- A filtragem só acontece quando não há resposta pendente ("só a oferta
  muda"). As exceções são o "repetir?", que deixa de perguntar, e os casos que
  abortam.
- Dentro de um ensaio, o "escolha um" para no primeiro modo útil, porque o
  ensaio de fora só precisa saber se existe um (`b5394b0`, só velocidade).

## Versões de regra

"Partidas antigas mantêm a regra antiga" é um mecanismo do Python original,
criado em `dd6f7a8` (28/09/2026). A referência só acrescentou uma versão.

**Onde fica**

- **As constantes:** `src/goa2/domain/rules_version.py` tem uma constante
  inteira por mudança de regra e `CURRENT_RULES_VERSION`, que é a mais alta.
- **No estado:** `GameState.rules_version`, em `domain/state.py`, vale 0 por
  padrão. Ele é salvo junto com o estado, e saves de antes do mecanismo
  carregam como 0.
- **Na criação:** `GameSetup.create_game(..., rules_version=CURRENT_RULES_VERSION)`,
  em `engine/setup.py`.
- **No replay:** o cabeçalho do log de replay grava `rules_version`
  (`record_setup`, em `server/replay.py`). Os pontos de criação passam
  `state.rules_version` para ele (`routes_games.py` e `routes_draft.py`). Ao
  reconstruir, `build_session_from_setup` lê `setup.get("rules_version", 0)`.
  Por isso um log sem a chave reconstrói na versão 0.
- **Nas regras:** cada regra testa `state.rules_version >= X` para o
  comportamento novo, ou `< X` para o antigo.

**Como uma partida escolhe a sua versão.** Ao ser criada, a partida recebe a
versão atual do código e a mantém pela vida toda. Replay e rewind reconstroem a
partida com a versão gravada. O motivo está no cabeçalho do arquivo:

> "Rewinds and replays rebuild a game by re-running its recorded decisions, so
> a rule change that alters which decisions the engine asks for must be gated
> on this version; otherwise games started before the change can no longer
> rebuild."

**As versões existentes**

| Versão | Constante | O que muda | Origem | Commit |
|---|---|---|---|---|
| 1 | `REPERFORM_OFFERS_REPLACEMENT` | ao reexecutar uma ação primária, pode trocar por Viagem rápida ou Limpar | Python original | `dd6f7a8` |
| 2 | `ATTACK_IMMUNITY_COVERS_WHOLE_ACTION` | a imunidade a ataques cobre todo efeito do ataque | Python original | `c2274a6` |
| 3 | `HURRY_UP_INITIATIVE_OVERRIDE` | Hurry Up! muda a iniciativa só enquanto a carta não foi resolvida | Python original | `9e2c980` |
| 4 | `TARGET_DEFEAT_LOG` | "se o alvo for (ou não) derrotado" lê o registro de derrotas | Python original | `038bcb5` |
| 5 | `EMPTY_MEANS_NOT_OBSTACLE` | casa que é obstáculo para quem age não é casa vazia | Python original | `038bcb5` |
| 6 | `TOKENS_CANNOT_CROSS_MINES` | ficha movida (o Pyro) não atravessa minas | Python original | `038bcb5` |
| 7 | `THIS_TURN_OUTLASTS_END_OF_TURN` | efeitos "this turn" valem durante os gatilhos de fim de turno | Python original | `949ee11` |
| 8 | `SIGILS_BIRD_SINGLE_TARGET_PROMPT` | o pássaro das Rune Sigils oferece unidades e lacaios juntos | Python original | `86c4faf` |
| 9 | `ROLLING_STONE_SKIPS_DENIED_SPACES` | a Rolling Stone pula as casas que contam como obstáculo | Python original | `86c4faf` |
| 10 | `SHARED_ACTION_LIFECYCLE` | movimentos forçados e repetições são ações completas | Python original | `d9a21f3` |
| 11 | `TOKENS_BLOCK_HERO_RESPAWN` | uma ficha no ponto de renascimento bloqueia o herói | Python original | `0f9f937` |
| 12 | `CHARGE_ANCHOR_IS_TARGETABLE` | o destino da investida precisa de um inimigo que a ação consiga afetar (item 2) | **referência** | `0d262f7` |

**O que a referência versionou e o que não versionou.**

- Só a mudança das investidas ganhou versão.
- As mudanças de menu dos itens 4, 5, 7, 8 e 9 foram feitas para não precisar
  de versão: só a oferta muda, e as respostas gravadas continuam aceitas.
  Isso foi corrigido de propósito em `e43162c`, depois que `51cb4b1` quebrou um
  rewind.
- As mudanças que **tiram uma pergunta** ficaram sem versão:
  - a risada (`e21bb26`);
  - o "repetir?" (`7995d5f`);
  - o aborto do menu de carta executada quando nenhuma opção sobra
    (`879a7d8`);
  - o aborto da escolha de magia quando nenhuma é lançável (`879a7d8`).

**Atenção para a conferência.** Quem monta um `GameState` direto começa na
versão 0, isto é, nas regras mais antigas. O construtor de cenários dos testes
de efeito do Python (`tests/engine/effects/builders.py`) faz isso. Os testes
que exercitam uma regra nova ajustam a versão à mão.

## Pontos que pedem decisão

1. **Respostas que não foram oferecidas continuam aceitas.** Nos itens 4, 5, 7,
   8 e 9, a referência filtra só a oferta, e o motor ainda aceita a opção
   escondida. O servidor não confere se a resposta estava entre as opções. O
   Rust deve aceitar também (conferência exata e replays antigos) ou recusar
   (mais limpo)?
2. **Perguntas removidas sem versão.** São quatro: a risada, o "repetir?", o
   aborto do menu de carta executada e o aborto da escolha de magia. Uma
   partida gravada antes que passou por uma dessas perguntas não refaz igual
   (leitura do código, não testado). O Rust vai precisar refazer partidas
   gravadas no Python? Se sim, essas mudanças precisam de versão.
3. **Número da versão 12.** A referência usa o 12 para a sua regra. Se o Python
   original criar a sua própria versão 12, as duas vão colidir no próximo
   merge. Convém combinar a numeração com o Python original (por exemplo,
   reservar uma faixa para a referência) antes de o Rust gravar partidas.
4. **O ensaio é uma aproximação.** "Nada para escolher" vira "aborta antes de
   qualquer pergunta e sem evento", com profundidades 0, 1 e 2 e um limite de
   500 passos. Nos casos de borda vale a implementação, não o livro de regras.
   Exemplo: uma pergunta anterior que não muda nada mantém a ação no menu.
   Para a conferência, o Rust precisa copiar exatamente esse comportamento.
   Confirmar que é isso que queremos.
5. **De onde vem a regra que sustenta o ensaio.** A frase "não se pode fazer
   uma ação cuja primeira escolha obrigatória está vazia" está no commit
   `879a7d8`, e o texto da Mad Dash a reforça ("If you cannot make this move,
   you cannot attack"). Mas ela não está no `deterministic_rules.md` do Python
   original. Confirmar a fonte.
6. **A risada só existe na referência.** O doc da IA diz que o jogo principal
   ainda pergunta. No caso das investidas, há registro de conversa com o Pedro.
   No caso da risada, não há. Levar ao Python original?
7. **O empate de iniciativa fica no servidor, não no motor.** Se o Rust
   substituir só o motor, a checagem continua no servidor Python. Se substituir
   também o servidor, ela precisa ir junto.
8. **A ref do Python original é de 28/11.** O que o Python original fez depois
   disso não está comparado aqui. É preciso refazer a comparação a cada
   atualização.

## Apêndice: commits que não são diferença de regra

Abaixo estão os commits da faixa que tocam `src/goa2` e não mudam regra nem
menu, ou que, além de uma parte já descrita acima, têm uma parte só de bot. Os
outros 207 commits da faixa só tocam `src/automata` (o bot), `tests`, `docs`,
`pyproject.toml`, `uv.lock` e `.gitignore`.

- `dc95744` (07/12): bot. O degrau 2 passa a ser jogado pelo híbrido; só muda `server/bot_factory.py`.
- `b5394b0` (05/12): regra de bolso (correções da varredura de 05/12) e velocidade no motor. No ensaio, o "escolha um" para no primeiro modo útil, e as fichas são copiadas rasas. As partidas são idênticas (mesmo resumo de bancada).
- `a8b733a` (04/12): velocidade. As simulações ficam 14% mais rápidas, com resultado idêntico: filtros de alcance primeiro, barreiras só com efeito de barreira, cópias rasas.
- `e818e8e` (03/12): velocidade. Cópia rasa de carta.
- `c6ecb50` (03/12): bot (nota rápida das cartas). A parte do motor está no item 5.
- `de92ef8` (03/12): bot. A nota rápida pergunta ao menu do motor (`exact_cards`); só muda `bot_factory.py`.
- `51cb4b1` (02/12): bot (pesado imune, carga do híbrido). A parte do motor está no item 9.
- `fc8cfa5` (02/12): servidor. Variável `GOA2_HYBRID_VALUE_MODEL` para os bots.
- `0735ec7` (29/11): bots. Modelo de valor compacto, opcional.
- `4495966` (29/11): bots. Zona de batalha e dicas do bot ao vivo.
- `acf32c2` (28/11): bots. A escolha da regra de bolso é mantida sem evidência contrária.
- `6e3a275` (28/11): bots. Busca em vários processos.
- `2619430` (28/11): velocidade. O trabalho que não depende do candidato roda uma vez por seleção.
- `37945ca` (28/11): velocidade. As cópias da busca compartilham as casas, e um só validador serve todos os estados.
- `3e1ed60` (28/11): velocidade. A aritmética de hex não passa pela validação do pydantic; o hash e a ordem são os mesmos.
- `5d7d5e5` (28/11): velocidade. Viagem rápida e topologia nas simulações do bot.
- `314948e` (28/11): merge do Python original (`0f9f937`) na referência; não traz nada próprio.
- `8729dc9` (28/09, ludoroo): pouso da pilha Gen1. Ganchos de bot no motor (parar antes de um passo, sessão sem cópias de desfazer) e servidor de bots.
- `22cef92` (28/09, ludoroo): limites da busca e replays de bot. A resposta automática de um bot congela o desfazer, como a do relógio.
- `ddc46d2` (28/09, Lucas): merge do Python original da época; sem efeito no diff líquido.
- `22f4b23` (28/09, ludoroo): sincroniza correções do Python original (volta de lacaio, tempo de efeito); no diff líquido, igual ao Python original.
- `b511ba8` (28/09, ludoroo): bot. Amostragem do prior.
- `851f96a` (25/09, ludoroo): adaptadores do modelo aprendido. `GameState.game_type` passa a ser guardado, e só o bot e o treino o leem.
- `f44027e` (25/09, ludoroo): bot. Runtime aprendido e busca.
- `7e75671` (25/09, ludoroo): runtime do bot clássico.
  - Cria `domain/card_knowledge.py` e o registro `public_revealed_cards` (as cartas que todos já viram, para o bot sortear as mãos escondidas). As chamadas no motor só registram e não decidem nada.
  - Coloca os bots no servidor e guarda `bot_specs` no save.
