# Como o jogo ao vivo usa o motor Rust

Type: grilling
Status: closed

## Question

Quando o Pedro decidir trocar, como o servidor do jogo ao vivo passa a usar o Rust: fica em Python chamando o motor por uma ponte, ou também vai para o Rust? E o que acontece com o que hoje mora no servidor:
- as regras, como o empate de iniciativa;
- os 2 acessos ao interior do motor;
- a visão por jogador e os eventos para o frontend;
- a persistência e o replay?

Pelo inventário, essa resposta decide metade das linhas "fica igual". Trocar de fato é decisão do Pedro e está fora do escopo; aqui se decide só como seria.

## Answer

Decidido pelas regras fundamentais do Jonathan (07/12/2026, `CLAUDE.md`): o backend Rust substitui o backend Python 100%, servidor incluído, e tem de funcionar com o frontend da main sem mudar o frontend. Não há ponte com o Python. O que o frontend espera está em `docs/pesquisa/contrato-frontend.md`. No empate de iniciativa fica a regra da referência (só os empatados escolhem), e o defeito de tela do frontend `master` foi aceito (`docs/diferencas-de-regra.md`). Desfazer, rewind e o resto do que é só do jogo ao vivo são liga/desliga por partida.
