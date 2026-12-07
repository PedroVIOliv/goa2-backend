# Inventário das funções do motor de referência

Type: research
Status: resolved
Pesquisa: branch `research/inventario`, arquivo `docs/pesquisa/inventario-do-motor.md`

## Question

O que o motor de referência oferece hoje, quem usa cada função (servidor ao vivo, bot, scripts, testes) e qual a proposta para cada uma no Rust: fica igual, muda de forma ou deixa de existir (com justificativa)?

O inventário cobre:
- regras e fases;
- a pilha de passos (~138 tipos);
- filtros e validação;
- os 580 efeitos em 34 arquivos;
- os dados dos 38 heróis e os mapas;
- persistência e sessões;
- replays;
- visões por jogador e informação oculta;
- eventos para o frontend;
- o ensaio de cartas usado pela regra de bolso;
- draft, estatísticas, sorteio e sementes.

## Answer

Documento: [docs/pesquisa/inventario-do-motor.md](../../../docs/pesquisa/inventario-do-motor.md) (pesquisa de 07/12/2026, branch `research/inventario`, commit `5d687a9`, sobre a referência em `dc95744`).

Em resumo:
- **Interpretador de pilha de passos.** Um passo que precisa de escolha devolve um pedido e o laço para. A resposta faz o passo rodar de novo desde o começo. O Rust não precisa de nenhum mecanismo especial de pausa.
- **Passos:** 137 tipos em 11 famílias. O enum tem 139 valores: 2 estão mortos e 1 é apelido. Os efeitos usam cerca de 100 deles.
- **Filtros e validação:** 53 filtros e o serviço de validação, com 1.158 linhas.
- **Efeitos:** 580 efeitos e 22 magias.
  - 82% são receita fixa: não leem o estado ao montar os passos.
  - Nenhum efeito define passo ou filtro próprio.
  - As ultimates de Brynn, Ignatia e Mrak ficam dentro do motor.
- **Sorteio:** só na criação da partida (a moeda do desempate e a ordem das minas), com o `random.Random` do Python. O servidor usa sementes de 128 bits.
- **Versões de regra:** 12, com cerca de 25 portões no código. O bot e a geração usam só a versão atual.
- **Cópias de estado:** 7 caminhos de cópia (cópia profunda, JSON para o desfazer, pickle, cópia de passos). O código anota 1,4 ms por cópia.
- **O ensaio é regra do motor:** uma ação sem candidato não aparece no menu. Ele depende de uma profundidade guardada fora do estado (uma variável de contexto, `probe.py:28`) e do sinal "saiu algum evento?". Ou seja, os eventos fazem parte da regra.
- **O bot entra fundo no motor:** lê o tipo do passo no topo da pilha e a receita das cartas (filtros de alvo e de alcance). Já o servidor usa uma API estreita (criar partida, sessão, visão por jogador, persistência, replay) mais 2 acessos internos.
- **Deixa de existir no Rust:** o registro de passos na importação, a cópia automática de passos aninhados, a religação de cartas e fichas compartilhadas, os truques de cópia barata e os ids aleatórios com o conserto deles a cada lance.

Perguntas que isso abriu:
- Viraram tickets: [Dados dos heróis e mapas no Rust](11-dados-dos-herois-e-mapas.md), [Onde a ordem dos conjuntos muda o resultado no Python](12-ordem-dos-conjuntos-no-python.md) e [Como o jogo ao vivo usa o motor Rust](13-jogo-ao-vivo-usa-o-rust.md).
- Foram anotadas em tickets existentes:
  - no 09: os saves do Python e o sorteio da criação;
  - no 07: a regra de bolso lê a receita das cartas;
  - no 08: copiar o ensaio à risca ou fixar uma regra mais limpa.
- Foi para a névoa: draft e posição inicial como decisões do bot.
