# Versões de regra e partidas antigas

Type: grilling
Status: open
Blocked by: 01

## Question

O motor de referência guarda uma versão de regras por partida (de 0 a 12). Partidas antigas mantêm a regra antiga, e quatro perguntas foram removidas sem versão, o que impede partidas gravadas antes de serem refeitas iguais. Daí duas perguntas:
- O Rust implementa todas as versões ou só a atual?
- O Rust precisa abrir e refazer partidas e replays gravados pelo Python? E quais: os do jogo ao vivo, os do bot, os dos testes?

Notas do inventário:
- O servidor salva as partidas em JSON com a pilha de passos dentro. O Rust precisa abrir esses saves? Recomendação do inventário: na hora da troca, refazer as partidas em andamento a partir do replay.
- O único sorteio das regras acontece na criação da partida (moeda do desempate e ordem das minas), com o Mersenne Twister do Python e semente inteira ou em texto. Para refazer partidas antigas, ou o Rust copia esse gerador exatamente, ou o replay passa a gravar o resultado do sorteio.

Nota da pesquisa de bibliotecas: os geradores das bibliotecas podem mudar valores entre versões. Para repetir partidas por muito tempo, os sorteios (faixa, embaralhar) precisam ser escritos à mão sobre um gerador fixo.
