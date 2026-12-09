"""Exporta os ganchos que cada efeito de carta define no Python, para `tests/fixtures/ganchos.json`.

Diferente de `export_effects.py` (que alimenta o motor Rust em tempo de execução e só guarda os
ganchos que ele conhece), este arquivo é a **régua de prova** do teste `tests/effect_arms.rs`: para
cada `effect_id` (cartas e feitiços), todo nome público que a classe do efeito define ao longo da
sua cadeia de herança, abaixo de `CardEffect`. O teste do Rust exige um braço para cada gancho e
falha com qualquer nome que ele não sabe conferir (um gancho novo do Python não passa em silêncio).

Só os métodos entram (os atributos públicos de classe, como `move_distance`, só parametrizam o
`build_steps` da própria classe), mais `plays_two_cards`. `card_effect_public` é a interface de
`CardEffect`; um método público fora dela (hoje só `on_ultimate_unlocked`, que o motor procura com
`hasattr`) o teste tem de saber conferir à mão.

Uso (da raiz do repo, com o Python da referência):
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
    """Os métodos públicos que o efeito define abaixo de `CardEffect` (a cadeia de herança toda)."""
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
    # O último commit que mexeu em `src/goa2` (o `HEAD` da referência anda com a IA, que não conta).
    commit = subprocess.run(["git", "-C", str(GOA2.parents[1]), "log", "-1", "--format=%h", "--", "src/goa2"],
                            capture_output=True, text=True).stdout.strip()
    data = {
        "reference_commit": commit,
        "card_effect_public": sorted(base),
        "effects": effects,
        "spells": spells,
    }
    # Um efeito por linha: o arquivo fica pequeno e o `diff` de uma mudança do Python é legível.
    one = lambda k, v: f"  {json.dumps(k)}: {json.dumps(v, sort_keys=True)}"  # noqa: E731
    with open(out, "w") as f:
        f.write("{\n")
        f.write(f' "reference_commit": {json.dumps(commit)},\n')
        f.write(f' "card_effect_public": {json.dumps(data["card_effect_public"])},\n')
        for sec in ("effects", "spells"):
            f.write(f' "{sec}": {{\n' + ",\n".join(one(k, v) for k, v in data[sec].items()))
            f.write("\n }" + ("," if sec == "effects" else "") + "\n")
        f.write("}\n")
    print(len(effects), "efeitos,", len(spells), "feitiços,", len(defined), "métodos públicos definidos")


if __name__ == "__main__":
    main(sys.argv[1])
