"""Exporta os heróis do motor de referência para data/heroes.json.

Os dados das cartas continuam nascendo no Python (o Pedro segue escrevendo heróis lá);
o Rust lê este arquivo. Rodar de novo sempre que um herói mudar.

Uso (da raiz deste repo, com o Python da referência):
  REF=/var/www/html/goa2/goa2-backend.wt/ludoroo-ai
  PYTHONPATH=$REF/src $REF/.venv/bin/python tools/conferencia/export_heroes.py data/heroes.json
"""

import json
import subprocess
import sys

import goa2.data.heroes  # noqa: F401  (registra os heróis do jogo)
import goa2.data.heroes.knight  # noqa: F401  (heróis de teste: estão no vocabulário da rede)
import goa2.data.heroes.rogue  # noqa: F401
from goa2.data.heroes.registry import HeroRegistry, get_hero_difficulty_stars


def main(out: str) -> None:
    ref = goa2.data.heroes.__file__.rsplit("/src/", 1)[0]
    commit = subprocess.run(["git", "-C", ref, "rev-parse", "--short", "HEAD"],
                            capture_output=True, text=True).stdout.strip()
    playtest = set(HeroRegistry.list_heroes(include_playtest=True)) - set(HeroRegistry.list_heroes())
    heroes = []
    for name in HeroRegistry.list_heroes(include_playtest=True):
        hero = HeroRegistry.get(name).model_dump(mode="json")
        hero["difficulty_stars"] = get_hero_difficulty_stars(name)
        hero["is_playtest"] = name in playtest
        heroes.append(hero)
    with open(out, "w") as f:
        json.dump({"reference_commit": commit, "heroes": heroes}, f, indent=1, ensure_ascii=False)
        f.write("\n")
    print(len(heroes), "heróis, referência", commit)


if __name__ == "__main__":
    main(sys.argv[1])
