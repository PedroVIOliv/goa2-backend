"""Crossed log: a decision log is redone to the same state in both engines.

For each log (`replays/<id>.jsonl`, Python's format), redoes the game **in Python** (the same
function the server uses in the rewind: `goa2.server.replay`, with `ov_rewind` as a cursor
move) and **in Rust** (`examples/refazer_log.rs`), and compares the final state (`digest`) and the open
request (without `request_id`, which is drawn in each engine). With a log recorded by Python and another
recorded by the Rust server, the four combinations (recorded in Python / in Rust, redone in Python / in
Rust) come out of two calls.

With `--iguais A B` it also compares the two logs with each other, line by line, except what belongs to each
run (`ts`, `created_at`, `engine`, `game_id`): a game played by the same probe with the same
seed has to record the same log on both servers.

With `--hero-do-upgrade` (logs of games with bots): a bot upgrade `input` records in Python the
`hero` of whoever decided (the first bot with an upgrade to make), and the choice may be another
bot's card (`sel.hero_id`); Rust records the card's owner, which is what `Session::advance` accepts (only the
card of the hero who answers counts). The option swaps the record's `hero` for `sel.hero_id` in both logs, in the
copies Rust redoes and in the line comparison, and says how many records it swapped.

Usage (from the repo root, with the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  cargo build --release --example refazer_log
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/servidor/cruzar_log.py \\
      --rust target/release/examples/refazer_log py/replays/<id>.jsonl rs/replays/<id>.jsonl \\
      [--iguais [--prefixo]] [--hero-do-upgrade]

Exits with code 1 if any log does not redo equal.
"""

import argparse
import json
import os
import subprocess
import sys
import tempfile

from goa2.bootstrap import register_all_effects
from goa2.domain.models import GamePhase
from goa2.server.replay import (
    _apply_decision,
    build_session_from_setup,
    effective_decisions,
    load_replay,
)

# Without this the cards' effects do not exist and the redone game skips every ability (the server
# registers at start-up, `goa2/server/app.py`).
register_all_effects()


def card_id(c):
    return None if c is None else str(c.id)


def digest(state):
    """The same summary as `tools/conferencia/trace_games.py` and `state::digest` in Rust."""
    heroes = {}
    for team in state.teams.values():
        for h in team.heroes:
            heroes[str(h.id)] = {
                "hand": sorted(card_id(c) for c in h.hand),
                "discard": sorted(card_id(c) for c in h.discard_pile),
                "played": [card_id(c) for c in h.played_cards],
                "current": card_id(h.current_turn_card),
                "gold": h.gold,
                "level": h.level,
                "items": {k.value: v for k, v in sorted(h.items.items())},
            }
    return {
        "phase": state.phase.value,
        "round": state.round,
        "turn": state.turn,
        "loc": sorted([str(e), h.q, h.r] for e, h in state.entity_locations.items()),
        "heroes": heroes,
        "lives": {c.value: t.life_counters for c, t in state.teams.items()},
        "wave": dict(state.wave_counters),
        "bz": dict(state.battle_zones),
        "tie": state.tie_breaker_team.value,
    }


def python_state(path):
    """Redoes like `replay_game` (and the server's rewind): `ov_rewind` rebuilds the prefix."""
    setup, decisions = load_replay(path)
    session = build_session_from_setup(setup)
    for decision in decisions:
        if decision.get("type") == "ov_rewind":
            session = build_session_from_setup(setup)
            for earlier in effective_decisions(decisions, int(decision["to"])):
                _apply_decision(session, earlier)
        else:
            _apply_decision(session, decision)
    summary = json.loads(json.dumps(digest(session.state)))  # before asking for the open request
    # The open request, as the server gets it after a rewind (`_resolve_override`).
    request = None
    if session.state.phase not in (GamePhase.PLANNING, GamePhase.GAME_OVER):
        ask = session.advance(None).input_request
        if ask is not None:
            request = json.loads(json.dumps(ask.to_dict(), default=str))
            request.pop("request_id", None)
            request.pop("can_rollback", None)
    return {
        "decisions": len(decisions),
        "rewinds": sum(1 for d in decisions if d.get("type") == "ov_rewind"),
        "digest": summary,
        "request": request,
    }


def is_upgrade_input(record):
    sel = record.get("sel")
    return record.get("type") == "input" and isinstance(sel, dict) and "hero_id" in sel and "card_id" in sel


def hero_of_upgrade(record):
    """The record with the `hero` swapped for `sel.hero_id` (the chosen card's owner)."""
    if is_upgrade_input(record) and record.get("hero") != record["sel"]["hero_id"]:
        return {**record, "hero": record["sel"]["hero_id"]}
    return record


def rust_state(binary, path, normalize=False):
    if normalize:
        with open(path, encoding="utf-8") as f:
            records = [json.loads(line) for line in f if line.strip()]
        swapped = sum(1 for r in records if hero_of_upgrade(r) is not r)
        if swapped:
            print(f"       (upgrade hero swapped in {swapped} records of {path})")
        tmp = tempfile.NamedTemporaryFile("w", suffix=".jsonl", delete=False, encoding="utf-8")
        with tmp:
            for r in records:
                tmp.write(json.dumps(hero_of_upgrade(r), separators=(",", ":"), ensure_ascii=False) + "\n")
        try:
            return rust_state(binary, tmp.name)
        finally:
            os.unlink(tmp.name)
    out = subprocess.run([binary, path], capture_output=True, text=True, check=False)
    if out.returncode != 0:
        raise RuntimeError(out.stderr.strip() or f"code {out.returncode}")
    return json.loads(out.stdout)


def first_difference(a, b, path=""):
    if type(a) is not type(b):
        return f"{path}: {a!r} != {b!r}"
    if isinstance(a, dict):
        for k in sorted(a.keys() | b.keys()):
            if k not in a or k not in b:
                return f"{path}/{k}: on one side only"
            found = first_difference(a[k], b[k], f"{path}/{k}")
            if found:
                return found
    elif isinstance(a, list):
        if len(a) != len(b):
            return f"{path}: {len(a)} items != {len(b)} items"
        for i, (x, y) in enumerate(zip(a, b)):
            found = first_difference(x, y, f"{path}[{i}]")
            if found:
                return found
    elif a != b:
        return f"{path}: {a!r} != {b!r}"
    return None


# What changes from one run to another and is not a game decision.
RUN_KEYS = ("ts", "created_at", "engine", "game_id")


def log_lines(path, normalize=False):
    lines = []
    for line in open(path, encoding="utf-8"):
        if line.strip():
            # `parse_int` keeps the 128-bit seed whole.
            record = json.loads(line)
            if normalize:
                record = hero_of_upgrade(record)
            # The `request_id` of a `timer_timeout` is drawn in each engine (uuid4 in Python, derived
            # from the seed in Rust): it is not a game decision.
            skip = RUN_KEYS + (("request_id",) if record.get("type") == "timer_timeout" else ())
            lines.append({k: v for k, v in record.items() if k not in skip})
    return lines


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("logs", nargs="+")
    ap.add_argument("--rust", required=True, metavar="BINARY")
    ap.add_argument("--iguais", action="store_true", help="compares the first two logs with each other")
    ap.add_argument(
        "--prefixo",
        action="store_true",
        help="with --iguais: compares only up to where the shorter of the two logs reaches (game cut by the time)",
    )
    ap.add_argument("--hero-do-upgrade", action="store_true", help="the bot upgrade's `hero` is `sel.hero_id`")
    args = ap.parse_args()

    bad = 0
    for path in args.logs:
        try:
            py, rs = python_state(path), rust_state(args.rust, path, args.hero_do_upgrade)
        except Exception as e:  # noqa: BLE001
            print(f"FAILED {path}: {e}")
            bad += 1
            continue
        diff = first_difference(py, rs)
        extra = f"decisions {py['decisions']}, rewinds {py['rewinds']}"
        if diff:
            print(f"DIFFERS {path} ({extra}): {diff}")
            bad += 1
        else:
            print(f"EQUAL  {path} ({extra}): state and open request equal in Python and in Rust")
    if args.iguais:
        a, b = log_lines(args.logs[0], args.hero_do_upgrade), log_lines(args.logs[1], args.hero_do_upgrade)
        cut = min(len(a), len(b)) if args.prefixo else None
        diff = first_difference(a[:cut], b[:cut])
        if diff:
            print(f"LOGS DIFFER: {diff}")
            bad += 1
        elif args.prefixo:
            print(f"LOGS EQUAL in the prefix: {cut} lines ({len(a)} and {len(b)} in total), except {', '.join(RUN_KEYS)}")
        else:
            print(f"LOGS EQUAL: {len(a)} lines, except {', '.join(RUN_KEYS)}")
    sys.exit(1 if bad else 0)


main()
