# CLAUDE.md

Backend do Guards of Atlantis II em Rust: substitui o backend Python (`goa2-backend`, branch `ludoroo-ai`).

## Regras fundamentais (Jonathan, 07/12/2026)

**Prioridades, nesta ordem:**
1. **Paridade:** o backend Rust substitui o backend Python 100%: regras, API, eventos e visões por jogador. Exceção: herói beta (`is_playtest=True` no Python; hoje só a Cordelia) não é portado até sair oficialmente.
   - **Bot e geração de treino (Jonathan, 09/12/2026):** o Rust é a referência, sem comparar decisão a decisão com o Python. Continuam valendo a API de criação de bot que o frontend usa e os formatos que o treino em PyTorch lê (`.npz` e a exportação da rede).
2. **Performance em todas as etapas:** toda mudança é medida antes e depois.
3. **Estabilidade:** o jogo não pode quebrar.

**Restrições:**
1. Funcionar com o frontend da main (`goa2-frontend`, branch `master`): mesma API REST e WebSocket, mesmos eventos.
2. Compilar para Linux e macOS.
3. Seguir os padrões de desenvolvimento do Rust, não os do Python.
4. Zero estouro de memória.

**Máquinas-alvo:**
1. Linux Mint: Ryzen 5700X3D, RTX 5060 Ti 16 GB (x86_64).
2. Raspberry Pi 4 com 1 GB de RAM (aarch64 Linux).
3. MacBook Pro M3 Pro, 18 GB (aarch64 macOS).

## O que isso quer dizer no código

- **Regras iguais, código Rust.** O Python é o juiz das regras do jogo (a conferência compara decisão a decisão). Ele não é o modelo de como escrever, nem o juiz do bot.
- **Padrões Rust:** `cargo fmt` e `cargo clippy` sem avisos. Tipos em vez de texto: enum em vez de string, ids numéricos. Erro de entrada vira `Result`, não `panic`. Sem `unwrap` em dado que vem de fora.
- **Estabilidade:** nenhum `panic` alcançável no jogo ao vivo. `not_ported!` marca só o que falta portar; quando um herói estiver completo, nenhum caminho dele chega lá. O servidor isola cada partida: erro numa partida não derruba as outras.
- **Memória:** tudo limitado e previsível. Sem crescimento sem teto (históricos, caches, árvores de busca). O alvo menor tem 1 GB para o sistema inteiro.
- **Rewind e outras funções só do frontend:** o frontend usa rewind (voltar a partida), o treino não. Tudo o que só o jogo ao vivo precisa (histórico para rewind e o que mais aparecer) é uma opção liga/desliga por partida, e desligado não custa nada: nem memória, nem tempo.
- **Performance:** a régua de velocidade fica em `docs/construcao.md`. Mudança no caminho quente vem com o número antes e depois.

## Como trabalhar

- O andamento, a conferência, as convenções e as armadilhas estão em `docs/construcao.md`. O mapa de decisões fica em `.scratch/motor-rust/map.md`.
- Referência Python: `/var/www/html/goa2/goa2-backend.wt/ludoroo-ai` (commit dc95744). Use `.venv/bin/python`, com `PYTHONPATH=<ref>/src` e `PYTHONHASHSEED=0`.
- No PC de trabalho, as cpus 0-3,8-11 são da geração do bot. Toda compilação, teste e medição roda com `taskset -c 4-7,12-15 nice -n 19`.
- Rust em `~/.cargo/bin`: use `PATH=$HOME/.cargo/bin:$PATH`.
- Git: nenhuma atribuição ao Claude em commits, PRs ou issues. Push para `origin`.
- Idioma (Jonathan, 09/12/2026): tudo o que fica no repo é em inglês, inclusive nomes, comentários, documentação, mensagens do programa e commits. A conversa e os relatórios para o Jonathan continuam em português.
