# Diferenças de regra entre o Python original e a referência

Type: research
Status: resolved
Pesquisa: branch `research/diferencas-de-regra`, arquivo `docs/diferencas-de-regra.md`

## Question

Que mudanças de regra e de menu o motor de referência (`ludoroo-ai`) tem em relação ao Python original (`upstream/main`)?

Para cada uma: como é no Python original, como fizemos, por quê e em qual commit. Só entram regra e menu, nada estrutural ou de velocidade. O resultado é o documento `docs/diferencas-de-regra.md`, que o Rust segue.

## Answer

Documento: [docs/diferencas-de-regra.md](../../../docs/diferencas-de-regra.md) (pesquisa de 07/12/2026, branch `research/diferencas-de-regra`, commit `c92eec8`). A comparação usa o Python original como estava no último fetch, em 28/11/2026, e a `ludoroo-ai` em `dc95744`.

São **12 diferenças**:
- **3 de regra:**
  - empate de iniciativa: só os empatados escolhem; essa regra mora no servidor, não no motor;
  - investidas de Brogan, Garrus e Cutter: o destino precisa de um inimigo que a ação consiga afetar; é a **versão de regras 12**, contra a auditoria 1.4 do Python original;
  - o NebKher ri sem que o jogo pergunte.
- **7 de menu:** opções que não fariam nada deixam de ser oferecidas. Um "ensaio" numa cópia do jogo testa cada ataque, habilidade, feitiço, "escolha um", repetição, reexecução e viagem rápida antes de oferecer. Entra também o pedido refeito de lacaio no renascimento.
- **2 de formato,** sem efeito no jogo: a marca "revelado a quem escolhe" (regra A) e a resposta numérica no caminho das minas.

O motor tem **versões de regra por partida** (`rules_version`, de 0 a 12). As versões 1 a 11 vêm do Python original; só a 12 é nossa. O Rust segue a referência, incluindo a versão 12.

Perguntas que isso abriu:
- Viraram tickets: [Versões de regra e partidas antigas](09-versoes-de-regra-e-partidas-antigas.md) e [Respostas fora da oferta](10-respostas-fora-da-oferta.md).
- Foi anotado no ticket 08: o ensaio é uma aproximação, com profundidades 0, 1 e 2 e limite de 500 passos, e a conferência precisa cobrir os casos de borda dele.
- Foi anotado na névoa: regras que moram no servidor.
- Fica para combinar com o Python original, fora deste mapa: a numeração da versão 12 pode colidir com uma futura versão 12 de lá, e a risada do NebKher não tem registro de conversa.
