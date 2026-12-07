# Prova de conceito: uma fatia do motor e o medidor

Type: prototype
Status: closed

## Question

Numa fatia mínima do motor, qual é o ganho real sobre o Python na mesma situação, medido pelo critério do ticket 04? E o desenho orientado a dados se sustenta?

A fatia tem:
- tabuleiro pré-calculado;
- estado compacto e copiável;
- pilha de passos com mover, atacar e escolher;
- 2 heróis simples.

Notas da pesquisa de bibliotecas, que a medição tem de responder:
- a rede com `ort` ou com `tract`, ou o cálculo escrito à mão, com lotes de 1 a 64;
- formas fixas ou dinâmicas no lote;
- os binários do `ort` precisam de libc++, que o PC não tem. Confirmar, e se for o caso usar o plano B: carregar dinamicamente o ONNX Runtime oficial.

## Answer

**Fechado sem fazer (07/12/2026):** o Jonathan decidiu ir sem prova de conceito (ver o critério do vai/não vai). A fatia vira o começo do motor de verdade: o esqueleto com 2 heróis, medido pela régua de velocidade e conferido contra o Python. As perguntas da rede (`ort` × `tract` × cálculo à mão, lotes de 1 a 64, formas fixas ou dinâmicas, libc++) passam para o ticket da tradução para a rede.
