"""Prints each recipient's view at any decision of a recorded game.

Redoes the game in the reference's Python (the same choices: the agent is the recorder's, with the
same seed) up to the requested decision and shows each recipient's message (`{view,
input_request, awaiting_input, events}`, as `trace_games.py --views` builds it). Useful for
finding the difference when `cargo test --release --test trace` points to a different CRC at a
decision with no `vf` (the whole view only goes from time to time).

Usage (from the root of this repo, with the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/dump_view.py \\
      --trace tests/fixtures/traces/arien-brogan.jsonl.gz --game 0 --decision 120 --out /tmp/visoes

`--game` is the game's position in the file (from 0). Without `--out`, it prints the recipients and the CRCs.
With `--out DIR`, it writes `DIR/py-<n>-<recipient>.json` (wire JSON, with sorted keys, two spaces
of indentation, for `diff`). The Rust test writes its own with `VIEW_DUMP=DIR` (`rust-<n>-...`): at the
first divergence, or at the decision `VIEW_DUMP_AT=n`. With `--raw`, both also write
`.raw.json` (keys in the order each side emits them), to find a difference of order only.
"""

import argparse
import gzip
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import trace_games as tg  # noqa: E402  (next to this file)
from pydantic_core import to_json  # noqa: E402


def head_of(path, index):
    opener = gzip.open if str(path).endswith(".gz") else open
    with opener(path, "rt") as f:
        for n, line in enumerate(f):
            if n == index:
                return json.loads(line)["game"]
    sys.exit(f"{path} does not have game {index}")


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--trace", required=True, type=Path)
    ap.add_argument("--game", type=int, default=0)
    ap.add_argument("--decision", type=int, required=True)
    ap.add_argument("--out", type=Path)
    ap.add_argument("--raw", action="store_true",
                    help="also writes `py-<n>-<recipient>.raw.json`, in Python's order")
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
        sys.exit(f"the game ends before decision {a.decision}")

    state = live["state"]
    names = [str(h.id) for t in state.teams.values() for h in t.heroes] + ["spectator"]
    for n, (name, msg) in enumerate(zip(names, msgs)):
        raw = to_json(msg)
        canon = tg.canonical_bytes(raw)
        print(f"{n} {name}: {len(raw)} bytes, raw {tg.crc(raw)}, canonical {tg.crc(canon)}")
        if a.out:
            a.out.mkdir(parents=True, exist_ok=True)
            target = a.out / f"py-{a.decision}-{name}.json"
            target.write_text(json.dumps(json.loads(raw), sort_keys=True, indent=2,
                                         ensure_ascii=False) + "\n")
            if a.raw:
                (a.out / f"py-{a.decision}-{name}.raw.json").write_text(
                    json.dumps(json.loads(raw), indent=2, ensure_ascii=False) + "\n")
    if a.out:
        print(f"written to {a.out}")


if __name__ == "__main__":
    main()
