"""Grava partidas do bot aleatório (`RandomAgent`) para a conferência do B2 de `docs/pesquisa/bot-no-rust.md`.

O caminho é o do gerador de produção para a regra de bolso (`generate_heuristic_npz_game`): o
`run_game` do harness com um agente por herói (semente `semente_do_mundo * 16 + índice`, como a
produção semeia os `HeuristicAgent`), `max_rounds=200` (o 40 da produção corta a maior parte das
partidas aleatórias, que levam de 12 a 52 rodadas; o corte serve ao gerador para descartar partida
ruim, e aqui se quer até o fim) e o
`_HeuristicChoiceRecorder` de produção como `decision_observer`, que escreve a lista de lances
(`moves`) do `meta.json`. Só duas coisas ficam de fora: o `NpzGameRecorder` (as linhas `.npz` não
servem ao aleatório) e o `boundary_observer` (só observa as fronteiras estáveis; o aleatório não
as usa). Nada é editado na referência.

O Rust joga **só a partir da semente** (`bot/tests/random.rs`): cria a partida, semeia um
`RandomBot` por herói e a lista de lances tem de sair igual, lance a lance, e cada gerador tem de
ter gasto as mesmas palavras de 32 bits (`words`, contadas por `comum.CountingRandom`).

Grava `aleatorio.jsonl.gz` (um registro por partida: mesa, mapa, tipo, sementes, resultado e as
palavras gastas por herói) e `train/<semente>-NvN-aleatorio/meta.json` (os lances, em JSON compacto
para caber no teto de 15 MB da pasta).

Uso (da raiz deste repo; `regravar_bot.sh` roda todos os gravadores):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  CUDA_VISIBLE_DEVICES="" PYTHONHASHSEED=0 PYTHONDONTWRITEBYTECODE=1 PYTHONPATH=$REF/src \\
      taskset -c 4-7,12-15 nice -n 19 $REF/.venv/bin/python tools/conferencia/bot/gravar_aleatorio.py \\
      --out <pasta temporária> [--jogos nome,nome]
"""

import argparse
import gzip
import json
import time
from pathlib import Path

import comum

comum.exigir_ambiente()

SEMENTE_BASE = 970000  # abaixo de 1.000.000 (o intervalo de treino), longe da regra de bolso e da busca

FI, MAGMA, CLIFFS = "forgotten_island", "magma_and_ice", "vexing_cliffs_v2"
# (nome, semente, vermelho, azul, mapa, tipo). Todas até o fim (`max_rounds` 200). O
# gerador de produção joga LONG em `forgotten_island`; as outras mesas variam o tipo e o mapa para o
# aleatório passar por mais pedidos (as duas faixas, os heróis de várias peças, de duas cartas, de
# livro de feitiços e de vitória individual).
JOGOS = [
    ("a-1v1-arien-brogan", SEMENTE_BASE + 1, ["Arien"], ["Brogan"], FI, "LONG"),
    ("a-1v1-razzle-gydion", SEMENTE_BASE + 2, ["Razzle"], ["Gydion"], FI, "LONG"),
    ("a-1v1-emmitt-cutter", SEMENTE_BASE + 3, ["Emmitt"], ["Cutter"], CLIFFS, "QUICK"),
    ("a-2v2-min-hanu-trinkets-wuk", SEMENTE_BASE + 4, ["Min", "Hanu"], ["Trinkets", "Wuk"], FI, "LONG"),
    ("a-2v2-wasp-sabina-garrus-whisper", SEMENTE_BASE + 5, ["Wasp", "Sabina"], ["Garrus", "Whisper"], MAGMA, "LONG"),
    ("a-2v2-tali-xargatha-snorri-misa", SEMENTE_BASE + 6, ["Tali", "Xargatha"], ["Snorri", "Misa"], FI, "QUICK"),
    ("a-3v3-razzle-min-gydion-nebkher-tali-emmitt", SEMENTE_BASE + 7, ["Razzle", "Min", "Gydion"], ["NebKher", "Tali", "Emmitt"], FI, "LONG"),
    ("a-3v3-dodger-mortimer-ursafar-trinkets-misa-bain", SEMENTE_BASE + 8, ["Dodger", "Mortimer", "Ursafar"], ["Trinkets", "Misa", "Bain"], FI, "QUICK"),
    ("a-3v3-hanu-cutter-brynn-rowenna-takahide-tigerclaw", SEMENTE_BASE + 9, ["Hanu", "Cutter", "Brynn"], ["Rowenna", "Takahide", "Tigerclaw"], FI, "LONG"),
]
RODADAS = 200  # a produção usa 40, que corta a maior parte das partidas aleatórias (de 12 a 52 rodadas)


class Recorder:
    """O `NpzGameRecorder` que o `_HeuristicChoiceRecorder` espera, só com o que ele usa (`add_meta`)."""

    def __init__(self):
        self.meta = {}

    def add_meta(self, **kw):
        self.meta.update(kw)


def jogar(jogo, contar: bool):
    """Joga a partida pelo caminho de produção. `contar` troca o gerador de cada agente por um que
    conta as palavras gastas (mais lento: a régua joga sem ele). Devolve `(resultado, lances,
    agentes, heróis, segundos)`."""
    from automata.agents.random_agent import RandomAgent
    from automata.harness.game_runner import run_game
    from automata.training import native_generation as ng

    nome, semente, vermelho, azul, mapa, tipo = jogo
    heroes = [*ng._hero_ids(tuple(vermelho)), *ng._hero_ids(tuple(azul))]
    agentes = {h: RandomAgent(semente * 16 + i) for i, h in enumerate(heroes)}
    if contar:  # com a mesma semente, antes do primeiro sorteio
        for i, h in enumerate(heroes):
            agentes[h]._rng = comum.CountingRandom(semente * 16 + i)
    caminho = Path(ng.__file__).resolve().parents[2] / "goa2" / "data" / "maps" / f"{mapa}.json"
    rec = Recorder()
    inicio = time.perf_counter()
    resultado = run_game(
        list(vermelho), list(azul), agentes, map_path=str(caminho), game_type=tipo, seed=semente,
        max_rounds=RODADAS, decision_observer=ng._HeuristicChoiceRecorder(rec, agentes, picks=False),
    )
    return resultado, rec.meta["moves"], agentes, heroes, time.perf_counter() - inicio


def gravar_jogo(jogo, saida: Path) -> dict:
    nome, semente, vermelho, azul, mapa, tipo = jogo
    resultado, moves, agentes, heroes, segundos = jogar(jogo, contar=True)
    ruins = [h for i, h in enumerate(heroes) if not agentes[h]._rng.posicao_confere(semente * 16 + i)]
    if ruins:
        raise RuntimeError(f"{nome}: o contador de sorteios não explica o estado do gerador de {ruins}")
    tamanho = len(vermelho)
    pasta = saida / "train" / f"{semente:07d}-{tamanho}v{tamanho}-aleatorio"
    pasta.mkdir(parents=True, exist_ok=True)
    (pasta / "meta.json").write_text(json.dumps({
        "red": vermelho, "blue": azul, "split": "training", "world_seed": semente, "agent": "random",
        "winner": resultado.winner_side, "rounds": resultado.rounds, "moves": moves,
    }, separators=(",", ":")))
    print(f"{nome}: {len(moves)} lances, {resultado.rounds} rodadas, {resultado.reason}, "
          f"vencedor {resultado.winner}, {segundos:.1f} s", flush=True)
    return {
        "type": "game", "name": nome, "world_seed": semente, "map": mapa, "game_type": tipo,
        "red": vermelho, "blue": azul, "max_rounds": RODADAS,
        "agent_seeds": [semente * 16 + i for i in range(len(heroes))],
        "words": [agentes[h]._rng.words for h in heroes],  # na ordem dos heróis (vermelho, depois azul)
        "reason": resultado.reason, "winner": resultado.winner, "winner_side": resultado.winner_side,
        "rounds": resultado.rounds, "turns": resultado.turns, "decisions": len(moves),
        "dir": pasta.name,  # o tempo vai na régua (`regua.py`), não aqui: não é reproduzível
    }


def main() -> None:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--out", type=Path, required=True, help="pasta temporária (cria train/ dentro)")
    ap.add_argument("--jogos", help="nomes separados por vírgula (padrão: todos)")
    ap.add_argument("--arquivo", default="aleatorio.jsonl.gz")
    args = ap.parse_args()

    ref = comum.referencia()
    escolhidos = set(args.jogos.split(",")) if args.jogos else None
    jogos = [j for j in JOGOS if escolhidos is None or j[0] in escolhidos]
    args.out.mkdir(parents=True, exist_ok=True)
    cabecalho = {"type": "header", "tool": "gravar_aleatorio.py", "ref": ref,
                 "agent": {"kind": "random", "seed": "semente*16+indice", "max_rounds": RODADAS}}
    with gzip.GzipFile(args.out / args.arquivo, "wb", compresslevel=9, mtime=0) as f:
        f.write((json.dumps(cabecalho, separators=(",", ":")) + "\n").encode())
        for jogo in jogos:
            registro = gravar_jogo(jogo, args.out)
            f.write((json.dumps(registro, separators=(",", ":")) + "\n").encode())


if __name__ == "__main__":
    main()
