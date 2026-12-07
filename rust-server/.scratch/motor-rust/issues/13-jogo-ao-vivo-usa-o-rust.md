# Como o jogo ao vivo usa o motor Rust

Type: grilling
Status: open

## Question

Quando o Pedro decidir trocar, como o servidor do jogo ao vivo passa a usar o Rust: fica em Python chamando o motor por uma ponte, ou também vai para o Rust? E o que acontece com o que hoje mora no servidor:
- as regras, como o empate de iniciativa;
- os 2 acessos ao interior do motor;
- a visão por jogador e os eventos para o frontend;
- a persistência e o replay?

Pelo inventário, essa resposta decide metade das linhas "fica igual". Trocar de fato é decisão do Pedro e está fora do escopo; aqui se decide só como seria.
