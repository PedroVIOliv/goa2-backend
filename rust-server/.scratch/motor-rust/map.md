# Mapa: motor do GoA2 em Rust

Label: wayfinder:map

## Destination

O **backend Rust** (motor de regras, servidor da API e parte quente do bot) **substituindo o backend de referência em todos os usos**: jogo ao vivo com o frontend da main, bots e geração de partidas. Ele precisa ter todas as funções do motor de referência, exceto as que o Rust tornar desnecessárias, cada exceção justificada. O vai foi decidido em 07/12 sem prova de conceito; o mapa leva a construção junto com as decisões.

## Notes

- **Regras fundamentais (Jonathan, 07/12/2026), em `CLAUDE.md`:** prioridades 1. paridade de 100% com o backend Python, 2. performance em todas as etapas, 3. estabilidade. Restrições: funcionar com o frontend da main (`goa2-frontend` `master`), compilar para Linux e macOS, padrões do Rust e não do Python, zero estouro de memória. Alvos: o PC (Ryzen 5700X3D, RTX 5060 Ti 16 GB), um Raspberry Pi 4 com 1 GB e o MacBook Pro M3 Pro 18 GB.
- **O motor de referência é o Python da branch `ludoroo-ai`** (fork `jonathangoncalves/goa2-backend`, worktree local `/var/www/html/goa2/goa2-backend.wt/ludoroo-ai`): o Python original mais as nossas diferenças de regra. O Rust copia as regras dele; por dentro ele é livre, com foco em performance. Decisão de 07/12/2026.
- **O Python original continua vivo.** O Pedro segue escrevendo cartas e regras em Python até ele decidir trocar pelo Rust. Por isso:
  - a conferência de regras é permanente;
  - traduzir uma carta nova do Python para o Rust tem que ser quase mecânico. Desde 07/12 o código segue os padrões do Rust (regra fundamental): a tradução continua mecânica, mas para blocos Rust.
- **Escopo:** o motor, o servidor (a mesma API REST e WebSocket do Python, com os mesmos eventos e visões por jogador, para o frontend da main) e a parte quente do bot (busca ISMCTS, regra de bolso, tradução da posição para a rede). A geração de partidas roda inteira no Rust. O treino fica em Python (PyTorch) e conversa com o Rust por arquivo, sem ponte a cada lance.
- **As diferenças de regra ficam documentadas** em `docs/diferencas-de-regra.md`: como é no Python original e como fizemos. Só entram as de regra e de menu; as estruturais e as de velocidade não.
- **Pessoas:**
  - Jonathan decide. Ele não conhece Rust: explicar cada escolha em termos leigos.
  - Pedro é o dono do Python original e vai receber acesso a este repositório.
- **Máquinas:**
  - No PC de trabalho, a geração do bot ocupa as cpus 0-3,8-11. Builds e benchmarks do Rust rodam nas cpus 4-7,12-15, com `taskset -c 4-7,12-15 nice -n 19`.
  - O Mac (M3 Pro, ARM) pode ser usado à vontade, mas hoje está gerando partidas.
- **Execução dentro do mapa (07/12):** o motor é construído em etapas, começando pelo esqueleto (tabuleiro, estado, pilha de passos, fluxo do turno) com 2 heróis. Cada etapa é conferida contra o Python e medida pela régua de velocidade (ver o critério do vai/não vai). Os tickets de decisão são resolvidos quando a construção chega neles.
- **Método:** medir sempre antes e depois. Número estranho = olhar lance por lance antes de seguir.
- **Skills:**
  - `/grilling` e `/domain-modeling`, com o glossário em `CONTEXT.md`;
  - `/prototype` e `/research`;
  - as skills de carta do Python (`goa2-card-effects`, `goa2-card-effect-tests`) serão trazidas e adaptadas quando o jeito de escrever carta estiver decidido.
- **Git:**
  - push pelo alias `git@gitjonathan:jonathangoncalves/goa2-backend-rust.git`;
  - pesquisas em branches `research/<nome>`;
  - nenhuma atribuição ao Claude em commits, PRs ou issues.
- **Idioma:** português nos documentos; código, nomes e commits em inglês.

## Decisions so far

- [Diferenças de regra entre o Python original e a referência](issues/02-diferencas-de-regra.md): 3 de regra (empate, investidas na versão 12, risada do NebKher), 7 de menu (o ensaio corta opções que não fariam nada) e 2 de formato; documentadas em `docs/diferencas-de-regra.md`
- [Inventário das funções do motor de referência](issues/01-inventario-do-motor-de-referencia.md): o motor é um interpretador de pilha de passos (137 tipos, cerca de 100 usados pelos efeitos); 580 efeitos, 82% receita fixa; sorteio só na criação da partida; o ensaio e os eventos fazem parte da regra; o bot usa o interior do motor e o servidor, uma API estreita; detalhes em `docs/pesquisa/inventario-do-motor.md`
- [Bibliotecas Rust para as peças do motor e do bot](issues/03-bibliotecas-rust.md): `ort` ou `tract` para a rede (a prova de conceito decide), bits à mão em `[u64; 4]`, `tinyvec`, threads da biblioteca padrão, `rand_pcg`, `criterion`, `ndarray-npy`; estado no padrão copiar e jogar; a rede atual não exporta para ONNX sem um ajuste
- [Critério do vai/não vai](issues/04-criterio-vai-nao-vai.md): vai sem prova de conceito (decisão do Jonathan); fica a régua de velocidade: partidas aleatórias por segundo num núcleo, lances idênticos, contra o Python de hoje no mesmo PC
- [Tradução da posição para a rede](issues/05-traducao-para-a-rede.md): a mesma de hoje, bit a bit; a rede roda com a conta à mão no Rust; sorteio do bot igual ao do Python; primeiro porte só do caminho de produção; Pi com servidor e bots ao vivo, sem geração
- [Como o jogo ao vivo usa o motor Rust](issues/13-jogo-ao-vivo-usa-o-rust.md): o servidor também vai para o Rust, sem ponte, igual para o frontend da main; o que é só do jogo ao vivo (desfazer, rewind) é liga/desliga por partida

## Not yet specified

- Desenho interno definitivo do estado e da pilha de passos: sai da construção do esqueleto.
- Interface entre o motor e o bot: copiar o estado, listar e aplicar lances, sortear as cartas escondidas, threads, lotes para a rede.
- Como acompanhar as mudanças do motor de referência e do Python original durante o porte (revisão congelada mais lotes de atualização? acompanhamento contínuo?).
- Ordem de porte dos 38 heróis e 580 efeitos, e o critério de "herói pronto".
- Adaptar as skills de carta para o Rust.
- Estrutura do repositório, CI, build no PC (x86) e no Mac (ARM).
- Draft e posição inicial como decisões do bot no Rust ("toda escolha é estratégia"): o motor as oferece; quando o bot aprende a fazê-las é questão do roteiro do bot.
- Formato dos arquivos de partida para o treino (provavelmente o mesmo `.npz` de hoje).

## Out of scope

- [Prova de conceito](issues/06-prova-de-conceito.md): fechada sem fazer; o vai foi decidido sem ela e a fatia virou o esqueleto do motor de verdade.
- Treinar a rede em Rust: o treino fica em PyTorch.
- Trocar o motor do servidor ao vivo: decisão do Pedro.
- Frontend.
- Heróis beta (`is_playtest=True` no Python; hoje só a Cordelia): só quando saírem oficialmente (decisão do Jonathan, 07/12/2026).
