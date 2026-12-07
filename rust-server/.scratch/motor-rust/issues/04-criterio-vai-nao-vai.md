# Critério do vai/não vai

Type: grilling
Status: closed

## Question

Que ganho a prova de conceito precisa mostrar para valer escrever o motor completo?
- Medido em quê: partidas aleatórias por segundo, simulações do hybrid por segundo, cópias de estado?
- Em quais situações?
- Contra qual Python (mesma máquina, mesmos núcleos)?

## Answer

**Decisão do Jonathan (07/12/2026): vai, sem prova de conceito.** "Dane-se a prova de conceito, vamos partir ao que interessa."

O que ficou da conversa vira a **régua de velocidade do projeto**, medida a cada etapa, sem portão (não há faixa de vai/não vai):
- **o que se mede:** partidas aleatórias por segundo, num núcleo. Os dois motores jogam os mesmos heróis, com a mesma semente, escolhendo ao acaso entre as opções legais (o Python já tem `src/automata/agents/random_agent.py`). Lances diferentes anulam a medida. Diagnóstico à parte: custo de copiar o estado, listar as opções e aplicar uma escolha;
- **contra quem:** o Python de hoje como está (`ludoroo-ai` no commit do dia, Python 3.14, todas as otimizações atuais), no PC, um núcleo físico livre para cada lado, um de cada vez (cpu 5, com a gêmea 13 vazia; a geração segue nas cpus 0-3,8-11). Núcleo contra núcleo, sem threads; ganho extra com threads é bônus. O Mac só confere que compila e que o ganho tem a mesma ordem.
- **teste parelho:** o lado Rust só é comparável quando tem o esqueleto completo (estrutura do turno, ensaio, eventos, auras, validação); com menos, o número engana a favor do Rust.
