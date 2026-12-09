"""Exports the hooks each card effect defines in Python, to `tests/fixtures/ganchos.json`.

Unlike `export_effects.py` (which feeds the Rust engine at run time and only keeps the
hooks it knows), this file is the **proof yardstick** of the `tests/effect_arms.rs` test: for
each `effect_id` (cards and spells), every public name the effect's class defines along
its inheritance chain, below `CardEffect`. The Rust test requires an arm for each hook and
fails on any name it does not know how to check (a new Python hook does not pass in silence).

Only methods count (public class attributes, like `move_distance`, only parametrize the
class's own `build_steps`), plus `plays_two_cards`. `card_effect_public` is the interface of
`CardEffect`; a public method outside it (today only `on_ultimate_unlocked`, which the engine looks up with
`hasattr`) the test has to know how to check by hand.

Usage (from the repo root, with the reference's Python):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONHASHSEED=0 PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/export_ganchos.py \\
      tests/fixtures/ganchos.json
"""

import json
import subprocess
import sys
from pathlib import Path

from automata.runtime.effects import register_all_effects
from goa2.engine.effects import CardEffect, CardEffectRegistry

GOA2 = Path(sys.modules["goa2"].__file__).parent


def public_names(effect):
    """The public methods the effect defines below `CardEffect` (the whole inheritance chain)."""
    names = set()
    for cls in type(effect).__mro__:
        if cls in (CardEffect, object):
            break
        for name, value in vars(cls).items():
            if name.startswith("_"):
                continue
            if callable(value) or isinstance(value, (staticmethod, classmethod, property)):
                names.add(name)
    return sorted(names)


def describe(effect):
    return {
        "module": type(effect).__module__.rsplit(".", 1)[-1],
        "class": type(effect).__name__,
        "public": public_names(effect),
        "n_passive_configs": len(effect.get_passive_configs()),
        "n_stat_auras": len(effect.get_stat_auras()),
        "has_movement_aura": effect.get_movement_aura() is not None,
        "plays_two_cards": bool(effect.plays_two_cards),
    }


def main(out):
    register_all_effects()
    effects = {k: describe(v) for k, v in sorted(CardEffectRegistry._effects.items())}
    spells = {k: describe(v) for k, v in sorted(CardEffectRegistry._spell_effects.items())}
    base = {n for n in vars(CardEffect) if not n.startswith("_")}
    defined = {n for d in (*effects.values(), *spells.values()) for n in d["public"]}
    # The last commit that touched `src/goa2` (the reference's `HEAD` moves with the AI, which does not count).
    commit = subprocess.run(["git", "-C", str(GOA2.parents[1]), "log", "-1", "--format=%h", "--", "src/goa2"],
                            capture_output=True, text=True).stdout.strip()
    data = {
        "reference_commit": commit,
        "card_effect_public": sorted(base),
        "effects": effects,
        "spells": spells,
    }
    # One effect per line: the file stays small and the `diff` of a Python change is readable.
    one = lambda k, v: f"  {json.dumps(k)}: {json.dumps(v, sort_keys=True)}"  # noqa: E731
    with open(out, "w") as f:
        f.write("{\n")
        f.write(f' "reference_commit": {json.dumps(commit)},\n')
        f.write(f' "card_effect_public": {json.dumps(data["card_effect_public"])},\n')
        for sec in ("effects", "spells"):
            f.write(f' "{sec}": {{\n' + ",\n".join(one(k, v) for k, v in data[sec].items()))
            f.write("\n }" + ("," if sec == "effects" else "") + "\n")
        f.write("}\n")
    print(len(effects), "effects,", len(spells), "spells,", len(defined), "public methods defined")


if __name__ == "__main__":
    main(sys.argv[1])
