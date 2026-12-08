"""Imprime a visão de cada destinatário numa decisão qualquer de uma partida gravada.

Refaz a partida no Python da referência (as mesmas escolhas: o agente é o do gravador, com a
mesma semente) até a decisão pedida e mostra a mensagem de cada destinatário (`{view,
input_request, awaiting_input, events}`, como o `trace_games.py --views` a monta). Serve para
achar a diferença quando o `cargo test --release --test trace` aponta um CRC diferente numa
decisão sem `vf` (a visão inteira só vai de vez em quando).

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/dump_view.py \\
      --trace tests/fixtures/traces/arien-brogan.jsonl.gz --game 0 --decision 120 --out /tmp/visoes

`--game` é a posição da partida no arquivo (de 0). Sem `--out`, imprime os destinatários e os CRC.
Com `--out DIR`, escreve `DIR/py-<n>-<destinatário>.json` (JSON do fio, com chaves ordenadas, dois espaços
de indentação, para `diff`). O teste do Rust escreve o dele com `VIEW_DUMP=DIR` (`rust-<n>-...`): na
primeira divergência, ou na decisão de `VIEW_DUMP_AT=n`. Com `--raw`, os dois também escrevem
`.raw.json` (chaves na ordem em que cada lado as emite), para achar uma diferença só de ordem.
"""

import argparse
import gzip
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trace_games as tg  # noqa: E402  (ao lado deste arquivo)
from pydantic_core import to_json  # noqa: E402


def head_of(path, index):
    opener = gzip.open if str(path).endswith(".gz") else open
    with opener(path, "rt") as f:
        for n, line in enumerate(f):
            if n == index:
                return json.loads(line)["game"]
    sys.exit(f"{path} não tem a partida {index}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--trace", required=True, type=Path)
    ap.add_argument("--game", type=int, default=0)
    ap.add_argument("--decision", type=int, required=True)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--raw", action="store_true",
                    help="escreve também `py-<n>-<destinatário>.raw.json`, na ordem do Python")
    a = ap.parse_args()

    import goa2
    ref = goa2.__file__.rsplit("/src/", 1)[0]
    head = head_of(a.trace, a.game)
    live = tg.install_hooks()
    views = tg.Views(stop_at=a.decision)
    try:
        tg.play(live, ref, head["map"], head["red"], head["blue"], head["game_type"],
                head["seed"], head.get("agent", "random"), None, None, views)
    except tg.Stop as stop:
        msgs = stop.args[0]
    else:
        sys.exit(f"a partida acaba antes da decisão {a.decision}")

    state = live["state"]
    names = [str(h.id) for t in state.teams.values() for h in t.heroes] + ["spectator"]
    for n, (name, msg) in enumerate(zip(names, msgs)):
        raw = to_json(msg)
        canon = tg.canonical_bytes(raw)
        print(f"{n} {name}: {len(raw)} bytes, cru {tg.crc(raw)}, canônico {tg.crc(canon)}")
        if a.out:
            a.out.mkdir(parents=True, exist_ok=True)
            target = a.out / f"py-{a.decision}-{name}.json"
            target.write_text(json.dumps(json.loads(raw), sort_keys=True, indent=2,
                                         ensure_ascii=False) + "\n")
            if a.raw:
                (a.out / f"py-{a.decision}-{name}.raw.json").write_text(
                    json.dumps(json.loads(raw), indent=2, ensure_ascii=False) + "\n")
    if a.out:
        print(f"escrito em {a.out}")


if __name__ == "__main__":
    main()
