# Conferência permanente de regras

Type: grilling
Status: open
Blocked by: 01

## Question

Como comparar continuamente o motor Rust com o motor de referência? As posições podem vir exportadas do Python, ou dos testes do Python como fonte. Com que frequência a comparação roda? O que conta como divergência: os lances válidos como conjunto, o estado resultante, os eventos?

Nota da pesquisa de diferenças de regra: o "ensaio" que corta opções vazias do menu é uma aproximação, com profundidades 0, 1 e 2 e limite de 500 passos. Os lances oferecidos dependem dele, então a conferência precisa cobrir esses casos de borda. Os cenários dos testes do Python nascem na versão de regras 0, a menos que o teste mude a versão.

Nota do inventário: o ensaio depende de uma profundidade guardada fora do estado e do sinal "saiu algum evento?", ou seja, os eventos fazem parte da regra. Decidir entre copiar o ensaio à risca (profundidades 0, 1 e 2, teto de 500 passos) ou fixar uma regra mais limpa e registrá-la como diferença de regra.
