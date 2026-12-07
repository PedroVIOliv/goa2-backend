# Bibliotecas Rust para as peças do motor e do bot

Type: research
Status: claimed
Pesquisa: branch `research/bibliotecas-rust`, arquivo `docs/pesquisa/bibliotecas-rust.md`

## Question

Quais bibliotecas (crates) usar para cada peça?
- **Rede exportada do PyTorch:** comparar `ort` (ONNX Runtime), `tract`, `candle` e `tch` em maturidade, latência na CPU com lotes pequenos, suporte a Linux x86 e macOS ARM, licença e instalação.
- Conjuntos de bits de tamanho fixo.
- Listas sem alocação.
- Paralelismo.
- Sorteio rápido e reproduzível.
- Medição de desempenho.
- Leitura e escrita de `.npz`.
- Ponte com o Python, caso um dia seja preciso.

E também: como motores de jogo rápidos em Rust (xadrez, Go, jogos de cartas com MCTS) organizam o estado e as cópias?
