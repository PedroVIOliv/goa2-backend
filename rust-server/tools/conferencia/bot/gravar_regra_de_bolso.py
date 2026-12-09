"""Grava partidas inteiras da regra de bolso (o gerador `--heuristic`) para a conferência do bot (B0).

O caminho é o de produção: `automata.scripts.gen1_selfplay_npz._play` com `--heuristic`, que chama
`generate_heuristic_npz_game` (um `HeuristicAgent(seed=semente*16+índice, live_hints=True,
try_upgrades=True)` por herói, `run_game` do harness, o `NpzGameRecorder` gravando as linhas).
Nada é editado na referência: os métodos da `HeuristicAgent` são trocados neste processo
(`comum.instrumentar_regra_de_bolso`).

Por decisão grava: o pedido como o motor entrega (o `to_dict()` do pedido, em `req`, e os valores de
resposta de cada opção na **ordem crua**, em `opts`; no planejamento, a mão), a nota de cada opção
onde a regra de bolso calcula nota (`scores`, na ordem de `opts`/`hand`, bits do float64 em hexa;
`null` onde não houve nota), a resposta (`answer`), as palavras de 32 bits que o gerador de sorteio do
agente gastou (`words = [antes, depois]`, por herói; ver `agents` no começo da partida) e o CRC do
resumo do estado (`trace_games.digest`) antes da decisão. No planejamento, `scores_exatas`: as notas do
agente do servidor ao vivo (`exact_cards=True`, B3a) e, nas decisões da Ursafar e do Snorri, `sondas`
(`_enraged` e `_rune_active`). Em `internos`: as respostas de `_text_open`
(carta aberta ou fechada) e `_rehearse_defense` (ensaio de defesa) que a decisão pediu. Nos upgrades,
`upgrade_scores` traz as notas do ensaio.

No começo de cada partida os três caches por efeito da regra de bolso (`_TARGET_RULE_EFFECTS`,
`_COPY_EFFECTS`, `_PLAIN_TEXT_EFFECTS`) são esvaziados (`--sem-limpar` não os esvazia, para medir se
algum resultado muda com ou sem a limpeza).

As partidas são cortadas por `max_rounds` (o gerador de produção descarta a partida cortada; aqui o
`NpzGameRecorder` é trocado por uma subclasse que a publica com `winner: null` e `partial: true`),
para o material caber no git.

Uso (da raiz deste repo; `regravar_bot.sh` roda todos os gravadores):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_regra_de_bolso.py \\
      --out <pasta temporária> [--jogos nome,nome] [--sem-limpar]
"""

import argparse
import gzip
import json
import os
import shutil
import sys
import time
from pathlib import Path

import comum

comum.exigir_ambiente()

SEMENTE_BASE = 990000  # abaixo de 1.000.000: o intervalo de treino, como na produção

# (nome, semente, vermelho, azul, mapa, leva o .npz?). Todas LONG; cortadas em 3 rodadas, menos as `-completa`. O gerador
# de produção só joga `forgotten_island`; o outro mapa só entra na regra de bolso (o bot do servidor
# ao vivo joga todos). O `.npz` pesa ~3,3 KB por linha e o material vai para o git (teto de 15 MB), por
# isso só alguns jogos levam o `.npz` (os que, juntos, trazem mais heróis, os dois mapas e os três tamanhos de mesa); o `meta.json` (as jogadas) vai sempre.
FI, MAGMA = "forgotten_island", "magma_and_ice"
JOGOS = [
    ("h-1v1-arien-brogan", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], FI, True),
    ("h-1v1-razzle-nebkher", SEMENTE_BASE + 2, ["Razzle"], ["NebKher"], FI, False),
    ("h-1v1-gydion-tali", SEMENTE_BASE + 3, ["Gydion"], ["Tali"], FI, False),
    ("h-2v2-min-emmitt-dodger-mortimer", SEMENTE_BASE + 4, ["Min", "Emmitt"], ["Dodger", "Mortimer"], FI, True),
    ("h-2v2-snorri-hanu-wuk-xargatha", SEMENTE_BASE + 5, ["Snorri", "Hanu"], ["Wuk", "Xargatha"], FI, True),
    ("h-2v2-cutter-swift-silverarrow-ignatia", SEMENTE_BASE + 6, ["Cutter", "Swift"], ["Silverarrow", "Ignatia"], FI, False),
    ("h-2v2-magma-wasp-sabina-garrus-whisper", SEMENTE_BASE + 7, ["Wasp", "Sabina"], ["Garrus", "Whisper"], MAGMA, True),
    ("h-3v3-razzle-min-gydion-nebkher-tali-emmitt", SEMENTE_BASE + 8, ["Razzle", "Min", "Gydion"], ["NebKher", "Tali", "Emmitt"], FI, True),
    ("h-3v3-dodger-mortimer-ursafar-trinkets-misa-bain", SEMENTE_BASE + 9, ["Dodger", "Mortimer", "Ursafar"], ["Trinkets", "Misa", "Bain"], FI, True),
    ("h-3v3-mrak-widget-brynn-rowenna-takahide-tigerclaw", SEMENTE_BASE + 10, ["Mrak", "Widget", "Brynn"], ["Rowenna", "Takahide", "Tigerclaw"], FI, False),
    # Duas partidas até o fim (o teto de produção, 40 rodadas): trazem o vencedor, o fim da partida e as
    # linhas de valor com alvo. A 1v1 leva o `.npz` (a gravação do B6 confere o `winner`).
    ("h-1v1-arien-brogan-completa", SEMENTE_BASE + 11, ["Arien"], ["Brogan"], FI, True),
    ("h-2v2-min-emmitt-dodger-mortimer-completa", SEMENTE_BASE + 12, ["Min", "Emmitt"], ["Dodger", "Mortimer"], FI, False),
    # Duas partidas 1v1 até o fim em que um herói chega ao nível 8 e a carta suprema dele oferece uma passiva
    # opcional: trazem o pedido `CONFIRM_PASSIVE`, que nenhuma das outras tem (a passiva só abre no nível 8, e
    # as de 3 rodadas não chegam lá). As sementes saíram de uma varredura de partidas do Rust com a regra de
    # bolso (1v1, heróis de passiva opcional); o Python joga cada uma do seu jeito e o teste `free` confere.
    ("h-1v1-silverarrow-arien-completa", SEMENTE_BASE + 1019, ["Silverarrow"], ["Arien"], FI, False),
    ("h-1v1-swift-silverarrow-completa", SEMENTE_BASE + 1026, ["Swift"], ["Silverarrow"], FI, False),
    # Duas 1v1 cortadas em 3 rodadas que trazem dois caminhos de `choose_input` que as outras 14 não têm:
    # a escolha de fichas a limpar (`MultiSelect` de `clear_targets`, Mortimer e Swift) e a ficha que não
    # deixa nada ao resto do texto (`_pick_closes_the_text`, Rowenna e NebKher). Mesma varredura.
    ("h-1v1-mortimer-swift", SEMENTE_BASE + 3199, ["Mortimer"], ["Swift"], FI, False),
    ("h-1v1-rowenna-nebkher", SEMENTE_BASE + 3211, ["Rowenna"], ["NebKher"], FI, False),
]
RODADAS = 3
RODADAS_COMPLETA = 40  # `--max-rounds` de produção
TIPO = "LONG"


def job_de(jogo, saida: Path):
    """O trabalho que `gen1_selfplay_npz._play` recebe para esta partida (`--heuristic`)."""
    from automata.training.native_generation import NativeGenerationGame

    nome, semente, vermelho, azul, mapa, _ = jogo
    rodadas = RODADAS_COMPLETA if nome.endswith("-completa") else RODADAS
    game = NativeGenerationGame(
        world_seed=semente,
        seed_purpose="training",
        map_id=mapa,
        game_type=TIPO,
        red_composition=tuple(vermelho),
        blue_composition=tuple(azul),
    )
    tamanho = len(vermelho)
    pasta = saida / "train" / f"{semente:07d}-{tamanho}v{tamanho}"
    return (game, comum.config_de_producao("bot-b0", rodadas), pasta, None, None, True)


def gravar_jogo(jogo, saida: Path, limpar: bool) -> dict:
    from automata.scripts.gen1_selfplay_npz import _play
    from automata.training import native_generation as ng
    from trace_games import digest

    nome, semente, vermelho, azul, mapa, _ = jogo
    rodadas, tipo = (RODADAS_COMPLETA if nome.endswith("-completa") else RODADAS), TIPO
    if limpar:
        comum.limpar_caches_da_regra_de_bolso()
    comum.G.agentes.clear()
    comum.G.pendentes.clear()

    decisoes = []
    original = ng._HeuristicChoiceRecorder.record_decision

    def gravar(self, state, decision):
        rec = comum.tomar_pendente()
        if rec is None:
            raise RuntimeError(f"{nome}: decisão sem registro da regra de bolso")
        rec.pop("agent")
        rec["n"] = len(decisoes)
        rec["round"], rec["turn"] = state.round, state.turn
        rec["who"] = str(decision.hero_id)
        rec["crc"] = comum.crc(digest(state))
        if rec["tipo"] == "planning":
            plano = decision.planning
            esperado = [plano.kind.value, plano.card.id if plano.card else None]
        else:
            esperado = decision.selection
        if rec["answer"] != esperado:
            raise RuntimeError(f"{nome}: decisão {rec['n']}: o registro diz {rec['answer']!r}, o harness aplicou {esperado!r}")
        decisoes.append(rec)
        return original(self, state, decision)

    ng._HeuristicChoiceRecorder.record_decision = gravar
    try:
        job = job_de(jogo, saida)
        pasta = job[2]
        inicio = time.perf_counter()
        linha = _play(job)
        segundos = time.perf_counter() - inicio
    finally:
        ng._HeuristicChoiceRecorder.record_decision = original

    heroes = [h for h in comum.G.agentes]
    ruins = comum.conferir_agentes()
    if ruins:
        raise RuntimeError(f"{nome}: o contador de sorteios não explica o estado do gerador: sementes {ruins}")
    meta = json.loads((pasta / "meta.json").read_text())
    agentes = [{"seed": seed, "words": ag._rng.words} for ag, seed in heroes]
    print(f"{nome}: {len(decisoes)} decisões, {segundos:.1f} s; {linha}", flush=True)
    return {
        "type": "game",
        "name": nome,
        "world_seed": semente,
        "map": mapa,
        "game_type": tipo,
        "red": vermelho,
        "blue": azul,
        "max_rounds": rodadas,
        "agents": agentes,  # na ordem dos heróis (vermelho, depois azul): semente e palavras no fim
        "rounds": meta["rounds"],
        "winner": meta["winner"],
        "decisions": decisoes,
        "dir": pasta.name,  # o tempo vai na régua (`regua.py`), não aqui: não é reproduzível
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True, help="pasta temporária (cria train/ dentro)")
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: todos)")
    ap.add_argument("--sem-limpar", action="store_true", help="não esvazia os caches entre partidas")
    ap.add_argument("--arquivo", default="regra-de-bolso.jsonl.gz")
    args = ap.parse_args()

    ref = comum.referencia()
    comum.instrumentar_regra_de_bolso(registrar_exatas=True)
    comum.publicar_partida_cortada()
    escolhidos = set(args.jogos.split(",")) if args.jogos else None
    jogos = [j for j in JOGOS if escolhidos is None or j[0] in escolhidos]
    args.out.mkdir(parents=True, exist_ok=True)
    cabecalho = {"type": "header", "tool": "gravar_regra_de_bolso.py", "ref": ref,
                 "limpa_caches": not args.sem_limpar,
                 "agent": {"live_hints": True, "try_upgrades": True, "seed": "semente*16+indice"}}
    with gzip.GzipFile(args.out / args.arquivo, "wb", compresslevel=9, mtime=0) as f:
        f.write((json.dumps(cabecalho, separators=(",", ":")) + "\n").encode())
        for jogo in jogos:
            registro = gravar_jogo(jogo, args.out, not args.sem_limpar)
            f.write((json.dumps(registro, separators=(",", ":")) + "\n").encode())
    for jogo in jogos:
        pasta = args.out / "train" / f"{jogo[1]:07d}-{len(jogo[2])}v{len(jogo[2])}"
        if jogo[5]:
            comum.regravar_npz(pasta)
        else:  # fica só o meta.json (as jogadas); os `.npz` pesam
            for npz in pasta.glob("*.npz"):
                npz.unlink()


if __name__ == "__main__":
    main()
