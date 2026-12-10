"""Builds the tree that records games under production's rules, for `regravar_fixtures.py`.

The recorders (`trace_games.py`, `gravar_*.py`) play with the fork's bot code (`automata`), which
needs a few seams in `goa2` that production does not have (a `stop_before_step` hook, the public
reveal tracker, `create_rollback_snapshots`, `tied_hero_ids`). None of them decides anything. This
script copies production's `goa2` package (the rules, the data, the maps) and adds only those seams:

* `goa2/engine/handler.py`, `goa2/engine/session.py`, `goa2/domain/input.py`,
  `goa2/domain/card_knowledge.py` and `goa2/engine/probe.py` come from the fork: the differences there are the seams (checked
  with `diff` against production on 09/12/2026);
* `goa2/domain/state.py` is production's plus the fork's `game_type` and `public_revealed_cards`
  fields and `record_public_revealed_card`.

Every rules file (steps, filters, scripts, `rules_version.py`) stays production's, so the rules
version is 11 and no question is narrowed or removed.

Usage:
  python3 tools/conferencia/build_production_tree.py <production tree> <fork tree> <out dir>
then
  python3 tools/conferencia/regravar_fixtures.py --ref <out dir> --bot-src <fork tree>/src \\
      --python <fork tree>/.venv/bin/python
"""

import shutil
import sys
from pathlib import Path

SEAMS_FROM_THE_FORK = [
    "engine/handler.py",
    "engine/session.py",
    "domain/input.py",
    "domain/card_knowledge.py",
    # Only `probing()` is read (by `medir_cobertura.py`); production's rules never call the dry run.
    "engine/probe.py",
]


def replace_once(text, old, new):
    if text.count(old) != 1:
        sys.exit(f"state.py has changed: {old!r} found {text.count(old)} times")
    return text.replace(old, new)


def patch_state(path):
    text = path.read_text()
    text = replace_once(text, "    GamePhase,\n    Hero,", "    GamePhase,\n    GameType,\n    Hero,")
    text = replace_once(
        text,
        "class GameState(BaseModel):",
        "class PublicRevealedCard(BaseModel):\n"
        "    model_config = ConfigDict(frozen=True)\n\n"
        "    hero_id: str\n    card_id: str\n\n\n"
        "class GameState(BaseModel):",
    )
    text = replace_once(
        text,
        "    phase: GamePhase = GamePhase.SETUP\n",
        "    phase: GamePhase = GamePhase.SETUP\n    game_type: GameType = GameType.LONG\n",
    )
    text = replace_once(
        text,
        "    planning_done: list[HeroID] = Field(",
        "    public_revealed_cards: tuple[PublicRevealedCard, ...] = ()\n\n"
        "    planning_done: list[HeroID] = Field(",
    )
    text = replace_once(
        text,
        "    heroes_defeated_this_round: list[HeroID] = Field(default_factory=list)\n",
        "    heroes_defeated_this_round: list[HeroID] = Field(default_factory=list)\n\n"
        "    def record_public_revealed_card(self, hero_id, card_id) -> None:\n"
        "        record = PublicRevealedCard(hero_id=str(hero_id), card_id=str(card_id))\n"
        "        if record not in self.public_revealed_cards:\n"
        "            self.public_revealed_cards = (*self.public_revealed_cards, record)\n",
    )
    path.write_text(text)


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    production, fork, out = (Path(a) for a in sys.argv[1:])
    if out.exists():
        sys.exit(f"{out} exists: choose a new directory")
    shutil.copytree(
        production / "src/goa2", out / "src/goa2", ignore=shutil.ignore_patterns("__pycache__")
    )
    for seam in SEAMS_FROM_THE_FORK:
        shutil.copy2(fork / "src/goa2" / seam, out / "src/goa2" / seam)
    patch_state(out / "src/goa2/domain/state.py")
    print(f"built {out}")


if __name__ == "__main__":
    main()
