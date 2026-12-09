"""Log cruzado: um log de decisões se refaz no mesmo estado nos dois motores.

Para cada log (`replays/<id>.jsonl`, o formato do Python), refaz a partida **no Python** (a mesma
função que o servidor usa no rewind: `goa2.server.replay`, com `ov_rewind` como movimento de
cursor) e **no Rust** (`examples/refazer_log.rs`), e compara o estado final (`digest`) e o pedido em
aberto (sem `request_id`, que é sorteado em cada motor). Com um log gravado pelo Python e outro
gravado pelo servidor Rust, as quatro combinações (gravou no Python / no Rust, refez no Python / no
Rust) saem de duas chamadas.

Com `--iguais A B` compara também os dois logs entre si, linha a linha, menos o que é de cada
execução (`ts`, `created_at`, `engine`, `game_id`): partida jogada pela mesma sonda com a mesma
semente tem de gravar o mesmo log nos dois servidores.

Com `--hero-do-upgrade` (logs de partidas com bots): um `input` de upgrade de bot grava no Python o
`hero` de quem decidiu (o primeiro bot com upgrade a fazer), e a escolha pode ser a carta de outro
bot (`sel.hero_id`); o Rust grava o dono da carta, que é o que o `Session::advance` aceita (só vale a
carta do herói que responde). A opção troca o `hero` do registro por `sel.hero_id` nos dois logs, nas
cópias que o Rust refaz e na comparação das linhas, e diz quantos registros trocou.

Uso (da raiz do repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  cargo build --release --example refazer_log
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/servidor/cruzar_log.py \\
      --rust target/release/examples/refazer_log py/replays/<id>.jsonl rs/replays/<id>.jsonl \\
      [--iguais [--prefixo]] [--hero-do-upgrade]

Sai com código 1 se algum log não se refaz igual.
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

# Sem isto os efeitos das cartas não existem e a partida refeita pula toda habilidade (o servidor
# registra na subida, `goa2/server/app.py`).
register_all_effects()


def card_id(c):
    return None if c is None else str(c.id)


def digest(state):
    """O mesmo resumo de `tools/conferencia/trace_games.py` e de `state::digest` no Rust."""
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
    """Refaz como `replay_game` (e o rewind do servidor): `ov_rewind` reconstrói o prefixo."""
    setup, decisions = load_replay(path)
    session = build_session_from_setup(setup)
    for decision in decisions:
        if decision.get("type") == "ov_rewind":
            session = build_session_from_setup(setup)
            for earlier in effective_decisions(decisions, int(decision["to"])):
                _apply_decision(session, earlier)
        else:
            _apply_decision(session, decision)
    summary = json.loads(json.dumps(digest(session.state)))  # antes de pedir o pedido em aberto
    # O pedido em aberto, como o servidor o obtém depois de um rewind (`_resolve_override`).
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
    """O registro com o `hero` trocado por `sel.hero_id` (o dono da carta escolhida)."""
    if is_upgrade_input(record) and record.get("hero") != record["sel"]["hero_id"]:
        return {**record, "hero": record["sel"]["hero_id"]}
    return record


def rust_state(binary, path, normalize=False):
    if normalize:
        with open(path, encoding="utf-8") as f:
            records = [json.loads(line) for line in f if line.strip()]
        swapped = sum(1 for r in records if hero_of_upgrade(r) is not r)
        if swapped:
            print(f"       (hero do upgrade trocado em {swapped} registros de {path})")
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
        raise RuntimeError(out.stderr.strip() or f"código {out.returncode}")
    return json.loads(out.stdout)


def first_difference(a, b, path=""):
    if type(a) is not type(b):
        return f"{path}: {a!r} != {b!r}"
    if isinstance(a, dict):
        for k in sorted(a.keys() | b.keys()):
            if k not in a or k not in b:
                return f"{path}/{k}: só de um lado"
            found = first_difference(a[k], b[k], f"{path}/{k}")
            if found:
                return found
    elif isinstance(a, list):
        if len(a) != len(b):
            return f"{path}: {len(a)} itens != {len(b)} itens"
        for i, (x, y) in enumerate(zip(a, b)):
            found = first_difference(x, y, f"{path}[{i}]")
            if found:
                return found
    elif a != b:
        return f"{path}: {a!r} != {b!r}"
    return None


# O que muda de uma execução para outra e não é decisão de jogo.
RUN_KEYS = ("ts", "created_at", "engine", "game_id")


def log_lines(path, normalize=False):
    lines = []
    for line in open(path, encoding="utf-8"):
        if line.strip():
            # `parse_int` mantém a semente de 128 bits inteira.
            record = json.loads(line)
            if normalize:
                record = hero_of_upgrade(record)
            # O `request_id` de um `timer_timeout` é sorteado em cada motor (uuid4 no Python, derivado
            # da semente no Rust): não é decisão de jogo.
            skip = RUN_KEYS + (("request_id",) if record.get("type") == "timer_timeout" else ())
            lines.append({k: v for k, v in record.items() if k not in skip})
    return lines


def main():
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("logs", nargs="+")
    ap.add_argument("--rust", required=True, metavar="BINARIO")
    ap.add_argument("--iguais", action="store_true", help="compara os dois primeiros logs entre si")
    ap.add_argument(
        "--prefixo",
        action="store_true",
        help="com --iguais: compara só até onde o menor dos dois logs chega (partida cortada pelo tempo)",
    )
    ap.add_argument("--hero-do-upgrade", action="store_true", help="o `hero` do upgrade de bot vale `sel.hero_id`")
    args = ap.parse_args()

    bad = 0
    for path in args.logs:
        try:
            py, rs = python_state(path), rust_state(args.rust, path, args.hero_do_upgrade)
        except Exception as e:  # noqa: BLE001
            print(f"FALHOU {path}: {e}")
            bad += 1
            continue
        diff = first_difference(py, rs)
        extra = f"decisões {py['decisions']}, rewinds {py['rewinds']}"
        if diff:
            print(f"DIFERE {path} ({extra}): {diff}")
            bad += 1
        else:
            print(f"IGUAL  {path} ({extra}): estado e pedido em aberto iguais no Python e no Rust")
    if args.iguais:
        a, b = log_lines(args.logs[0], args.hero_do_upgrade), log_lines(args.logs[1], args.hero_do_upgrade)
        cut = min(len(a), len(b)) if args.prefixo else None
        diff = first_difference(a[:cut], b[:cut])
        if diff:
            print(f"LOGS DIFEREM: {diff}")
            bad += 1
        elif args.prefixo:
            print(f"LOGS IGUAIS no prefixo: {cut} linhas ({len(a)} e {len(b)} no total), menos {', '.join(RUN_KEYS)}")
        else:
            print(f"LOGS IGUAIS: {len(a)} linhas, menos {', '.join(RUN_KEYS)}")
    sys.exit(1 if bad else 0)


main()
