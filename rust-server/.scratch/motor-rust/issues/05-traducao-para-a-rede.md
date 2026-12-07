# Tradução da posição para a rede

Type: grilling
Status: closed

## Question

O Rust deve produzir exatamente as mesmas entradas da rede que a tradução Python de hoje, para o h3-b e os sucessores funcionarem direto e a linhagem continuar? Ou um formato novo, com retreino do zero?

Nota da pesquisa de bibliotecas: a rede atual não exporta para ONNX como está. A camada de mensagens (`_MessageLayer`, em `src/automata/models/shared_encoder/model.py` da referência) monta um laço que depende dos dados, com `torch.unique(...).tolist()` e máscaras booleanas, e o exportador não captura isso. A correção é percorrer os pares fixos do esquema com máscara: mesma matemática, mas é uma mudança no modelo Python, e depois é preciso conferir que PyTorch e ONNX dão o mesmo resultado. Decidir quem faz e quando.

Vindas da prova de conceito (fechada sem fazer em 07/12), a medir quando a rede entrar no Rust:
- a rede com `ort` ou com `tract`, ou o cálculo escrito à mão, com lotes de 1 a 64;
- formas fixas ou dinâmicas no lote;
- os binários do `ort` precisam de libc++, que o PC não tem (conferido). Plano B: carregar dinamicamente o ONNX Runtime oficial.

## Answer

Decidido pelo Jonathan em 07/12/2026, com o desenho do bot (`docs/pesquisa/bot-no-rust.md`, seção 7):
- a tradução é a mesma de hoje, bit a bit: a h3-b e as sucessoras funcionam direto, e dá para conferir contra o Python;
- a rede roda com a conta escrita à mão no Rust, igual nas três máquinas. O modelo Python não é mexido e nada é instalado. `ort` e `tract` ficam fora, porque exigiriam corrigir o modelo (`torch.export` falha em `model.py:159`);
- o sorteio do bot é o do Python (mesmo gerador, mesma ordem), para a conferência exigir lances idênticos;
- o primeiro porte cobre só o caminho de produção;
- no Raspberry Pi rodam o servidor e os bots ao vivo, com teto de 200 MB, sem geração;
- a placa de vídeo na geração fica adiada até a rede passar de metade do tempo no Rust.
