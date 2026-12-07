# Motor GoA2 em Rust

Motor de regras de Guards of Atlantis II em Rust, feito para substituir o motor Python com as mesmas regras e muito mais velocidade para os bots.

## Language

### Motores

**Motor de referência**:
O motor Python da branch `ludoroo-ai`: o Python original mais as nossas diferenças de regra. É ele que o Rust copia.
_Avoid_: motor do bot, motor do fork

**Python original**:
O motor Python do `main` do repositório do Pedro.
_Avoid_: motor do Pedro, upstream

**Diferença de regra**:
Um comportamento de regra ou de menu em que o motor de referência difere do Python original. Mudança estrutural ou de velocidade não é diferença de regra.

**Conferência de regras**:
A verificação contínua de que o motor Rust e o motor de referência oferecem os mesmos lances e chegam aos mesmos resultados.
_Avoid_: paridade, teste diferencial

### Bot

**Parte quente do bot**:
O que roda a cada lance durante a geração de partidas: a busca, a regra de bolso e a tradução da posição para a rede.

**Regra de bolso**:
O bot de regras escritas à mão, que joga sem rede e serve de base para a busca.
_Avoid_: heurística (sozinho), bot antigo
