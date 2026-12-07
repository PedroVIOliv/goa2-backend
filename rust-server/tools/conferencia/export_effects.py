"""Exporta o que cada efeito de carta implementa, para data/effects.json.

Para cada id de efeito (cartas e magias): quais ganchos de `CardEffect` a classe sobrescreve
e os dados fixos (passivas, auras de valor e de movimento, "joga duas cartas"). O Rust usa
isso para saber, sem palpite, quando um gancho de um efeito ainda não portado faria algo.

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/export_effects.py data/effects.json
"""

import json
import sys

from automata.runtime.effects import register_all_effects
from goa2.engine.effects import CardEffect, CardEffectRegistry

HOOKS = ["build_steps", "build_defense_steps", "build_on_block_steps", "get_stat_auras",
         "get_movement_aura", "get_action_prevention_reason", "get_passive_config",
         "get_passive_configs", "should_offer_passive", "get_passive_steps",
         "get_steps", "get_steps_with_stats", "get_defense_steps", "get_on_block_steps"]


def describe(effect):
    cls = type(effect)
    overrides = [h for h in HOOKS if getattr(cls, h) is not getattr(CardEffect, h)]
    extra = sorted(n for n, v in vars(cls).items()
                   if callable(v) and not n.startswith("__") and n not in HOOKS)
    return {
        "class": cls.__name__,
        "module": cls.__module__.rsplit(".", 1)[-1],
        "overrides": overrides,
        "other_methods": extra,
        "plays_two_cards": bool(effect.plays_two_cards),
        "passive_configs": [c.model_dump(mode="json") for c in effect.get_passive_configs()],
        "stat_auras": [a.model_dump(mode="json") for a in effect.get_stat_auras()],
        "movement_aura": (m.model_dump(mode="json") if (m := effect.get_movement_aura()) else None),
    }


def main(out):
    register_all_effects()
    data = {
        "effects": {k: describe(v) for k, v in sorted(CardEffectRegistry._effects.items())},
        "spells": {k: describe(v) for k, v in sorted(CardEffectRegistry._spell_effects.items())},
    }
    with open(out, "w") as f:
        json.dump(data, f, indent=1, sort_keys=True)
        f.write("\n")
    print(len(data["effects"]), "efeitos,", len(data["spells"]), "magias")


if __name__ == "__main__":
    main(sys.argv[1])
