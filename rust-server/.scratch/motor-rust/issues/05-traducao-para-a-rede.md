# Tradução da posição para a rede

Type: grilling
Status: open

## Question

O Rust deve produzir exatamente as mesmas entradas da rede que a tradução Python de hoje, para o h3-b e os sucessores funcionarem direto e a linhagem continuar? Ou um formato novo, com retreino do zero?

Nota da pesquisa de bibliotecas: a rede atual não exporta para ONNX como está. A camada de mensagens (`_MessageLayer`, em `src/automata/models/shared_encoder/model.py` da referência) monta um laço que depende dos dados, com `torch.unique(...).tolist()` e máscaras booleanas, e o exportador não captura isso. A correção é percorrer os pares fixos do esquema com máscara: mesma matemática, mas é uma mudança no modelo Python, e depois é preciso conferir que PyTorch e ONNX dão o mesmo resultado. Decidir quem faz e quando: antes da prova de conceito ou dentro dela.
