# Bibliotecas Rust para as peças do motor e do bot

Type: research
Status: resolved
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

## Answer

Documento: [docs/pesquisa/bibliotecas-rust.md](../../../docs/pesquisa/bibliotecas-rust.md) (pesquisa de 07/12/2026, branch `research/bibliotecas-rust`, commit `4f2d015`; versões vistas nessa data).

Recomendações:

| Peça | Escolha | Alternativa |
|---|---|---|
| rede | `ort` 2.0.0-rc.15 (ONNX Runtime 1.31), versão fixada | `tract` (Rust puro; a prova de conceito decide entre os dois) |
| conjuntos de bits | `[u64; 4]` escrito à mão | — |
| listas sem alocação | `tinyvec` | — |
| paralelismo | threads da biblioteca padrão (`std::thread::scope`) | `rayon` |
| sorteio | `rand_pcg` (`Pcg64Mcg`) | — |
| medição | `criterion`, que guarda uma linha de base para comparar antes e depois | — |
| `.npz` | `ndarray-npy` | — |
| ponte com Python, se um dia for preciso | PyO3 + maturin, com custo de dezenas de ns por chamada | — |

O estado se organiza como nos motores rápidos de xadrez e Go: copiar e jogar, conjuntos de bits, índices em vez de ponteiros e `enum` para passos. Ficaram de fora: `candle` (faltam operações da nossa rede), `tch` (129 MB e TorchScript depreciado), `fixedbitset` e `smallvec`.

Riscos e aonde foram:
- **A rede não exporta como está.** A camada de mensagens monta um laço que depende dos dados (`torch.unique(...).tolist()`), e o exportador não captura isso. Conferido em `src/automata/models/shared_encoder/model.py`. A correção mantém a matemática, mas mexe no modelo Python da `ludoroo-ai`. Anotado no ticket 05.
- **Ninguém publica latência para uma rede do nosso tamanho.** Formas fixas ou dinâmicas, `ort`, `tract` ou cálculo à mão: só a medição decide. Anotado no ticket 06.
- **Os binários do `ort` precisam de libc++, que o PC não tem** (conferido: só libstdc++). O plano B é carregar o ONNX Runtime oficial dinamicamente. Anotado no ticket 06.
- **Sorteio fora do estado.** Pelo inventário, as regras só sorteiam na criação da partida, então o gerador da busca pode ficar fora do estado.
- **Partidas reproduzíveis por muito tempo** exigem escrever à mão os sorteios sobre o gerador, porque as bibliotecas mudam valores entre versões. Anotado no ticket 09.
