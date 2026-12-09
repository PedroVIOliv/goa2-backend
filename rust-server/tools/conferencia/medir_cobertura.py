"""Measures what the Python engine executes in a game: the card effects' coverage.

Used by `trace_games.py` (which records the result in the `coverage` field of each game).
The instrumentation is external: it swaps methods at run time (monkeypatch) and only counts; the
reference code is not edited and the game does not change (the parity check confirms: the re-recorded
decisions come out identical).

What is counted (only in the real game; the action rehearsal, `probe`, is kept apart):

- `hooks[effect][hook]`: how many times the effect's hook ran (`build_steps`,
  `build_defense_steps` with a result, `build_on_block_steps`, `get_passive_steps`,
  `should_offer_passive`, `get_action_prevention_reason`, `get_stat_auras` and
  `get_movement_aura` with a result). `@ult` counts any hook of the effect called with the
  hero at level 8 or more (the ultimate on); `get_action_prevention_reason=impede`, the
  calls that actually forbade the action.
- `built[effect][Step]` and `built_filters[effect][Filter]`: which step and filter classes
  the lists returned by the effect's `build_*`/`get_passive_steps` have (nested included),
  one count per list built.
- `ran[effect][Step]` and `ran_filters[effect][Filter]`: how many times each class, coming from the
  effect, ran to the end (a step that asks for a decision counts when it finishes; the filter counts per
  query: `apply` and `bind`). The steps that an effect's step creates at run time inherit its
  origin (the attack creates the defense, the selection creates the warning...).
- `probe[effect][Step]`: the same as `ran`, but inside the action-menu rehearsal.
- `steps[Step]` and `filters[Filter]`: the whole game, from any origin.

An effect is the effect id (`brutal_jab`); a spell is `spell:<id>`. In the per-effect maps, the step's
name is the class with the step's `prompt` (digits become `N`) when it has one:
`SelectStep[Select adjacent unit to attack]`. This way two selections of the same card count
separately. In `steps` (the whole game) it is only the class.
"""

import collections
import functools
import re

TAG = "_cov_effect"  # key in the step's `__dict__`: which effect it came from
ULT_LEVEL = 8

# Hooks that return a list of steps.
STEP_HOOKS = ("build_steps", "build_defense_steps", "build_on_block_steps", "get_passive_steps",
              "get_steps")
OTHER_HOOKS = ("should_offer_passive", "get_action_prevention_reason")
AURA_HOOKS = ("get_stat_auras", "get_movement_aura")


class Coverage:
    def __init__(self):
        self.live_state = None  # the game being recorded (the rehearsal's copies do not count)
        self.cur = None  # effect of the step that is running
        self.busy = set()
        self.start(None)

    def start(self, state):
        self.live_state = state
        self.hooks = collections.defaultdict(collections.Counter)
        self.built = collections.defaultdict(collections.Counter)
        self.built_filters = collections.defaultdict(collections.Counter)
        self.ran = collections.defaultdict(collections.Counter)
        self.ran_filters = collections.defaultdict(collections.Counter)
        self.probe = collections.defaultdict(collections.Counter)
        self.steps = collections.Counter()
        self.filters = collections.Counter()

    def export(self):
        def plain(d):
            return {k: dict(sorted(v.items())) for k, v in sorted(d.items())}

        return {
            "hooks": plain(self.hooks),
            "built": plain(self.built),
            "built_filters": plain(self.built_filters),
            "ran": plain(self.ran),
            "ran_filters": plain(self.ran_filters),
            "probe": plain(self.probe),
            "steps": dict(sorted(self.steps.items())),
            "filters": dict(sorted(self.filters.items())),
        }


def install():
    """Installs the counters (after `register_all_effects()`) and returns the `Coverage`."""
    from goa2.engine.effects import CardEffect, CardEffectRegistry
    from goa2.engine.filters_base import FilterCondition
    from goa2.engine.probe import probing
    from goa2.engine.steps import GameStep

    cov = Coverage()

    def counting():
        return cov.live_state is not None and probing() == 0

    def label(step):
        name = type(step).__name__
        prompt = step.__dict__.get("prompt")
        if isinstance(prompt, str) and prompt:
            name += "[" + re.sub(r"\d+", "N", prompt) + "]"
        return name

    # --- walking steps and filters ---------------------------------------------------------
    def filters_in(value):
        if isinstance(value, FilterCondition):
            yield value
            for name in type(value).model_fields:
                yield from filters_in(value.__dict__.get(name))
        elif isinstance(value, (list, tuple)):
            for item in value:
                yield from filters_in(item)
        elif isinstance(value, dict):
            for item in value.values():
                yield from filters_in(item)

    def walk_steps(value, visit):
        if isinstance(value, GameStep):
            visit(value)
            for name in type(value).model_fields:
                walk_steps(value.__dict__.get(name), visit)
        elif isinstance(value, (list, tuple)):
            for item in value:
                walk_steps(item, visit)
        elif isinstance(value, dict):
            for item in value.values():
                walk_steps(item, visit)

    def tag_steps(steps, effect, count):
        """Marks which effect the steps come from (without overwriting) and, if `count`, notes what there is."""

        def visit(step):
            step.__dict__.setdefault(TAG, effect)
            if count:
                cov.built[effect][label(step)] += 1
                for name in type(step).model_fields:
                    for flt in filters_in(step.__dict__.get(name)):
                        cov.built_filters[effect][type(flt).__name__] += 1

        walk_steps(steps, visit)

    # --- effect hooks ----------------------------------------------------------------
    def overrides(effect, hook):
        return getattr(type(effect), hook) is not getattr(CardEffect, hook)

    def wrap_hook(effect, key, hook):
        orig = getattr(effect, hook)

        @functools.wraps(orig)
        def wrapper(*args, **kwargs):
            result = orig(*args, **kwargs)
            real = counting()
            if hook in STEP_HOOKS:
                if result is not None:
                    tag_steps(result, key, real)
            if not real:
                return result
            if hook in AURA_HOOKS or hook == "build_defense_steps":
                if not result:
                    return result
            counts = cov.hooks[key]
            counts[hook] += 1
            if hook == "get_action_prevention_reason" and result is not None:
                counts["get_action_prevention_reason=impede"] += 1
            owner = args[1] if len(args) > 1 else None
            if getattr(owner, "level", 0) >= ULT_LEVEL:
                counts["@ult"] += 1
            return result

        setattr(effect, hook, wrapper)

    registries = ((CardEffectRegistry._effects, ""), (CardEffectRegistry._spell_effects, "spell:"))
    for effects, prefix in registries:
        for effect_id, effect in effects.items():
            for hook in (*STEP_HOOKS, *OTHER_HOOKS, *AURA_HOOKS):
                if overrides(effect, hook):
                    wrap_hook(effect, prefix + effect_id, hook)

    # --- steps -----------------------------------------------------------------------------
    def wrap_resolve(orig):
        @functools.wraps(orig)
        def resolve(self, state, context):
            if id(self) in cov.busy:  # a subclass's `super().resolve()`: already counted from outside
                return orig(self, state, context)
            effect = self.__dict__.get(TAG)
            previous, cov.cur = cov.cur, effect
            cov.busy.add(id(self))
            try:
                result = orig(self, state, context)
            finally:
                cov.cur = previous
                cov.busy.discard(id(self))
            if effect is not None and result.new_steps:
                tag_steps(result.new_steps, effect, False)
            if not result.requires_input:
                if state is cov.live_state:
                    cov.steps[type(self).__name__] += 1
                    if effect is not None:
                        cov.ran[effect][label(self)] += 1
                elif probing() > 0 and effect is not None:
                    cov.probe[effect][label(self)] += 1
            return result

        return resolve

    def subclasses(cls):
        for sub in cls.__subclasses__():
            yield sub
            yield from subclasses(sub)

    for cls in {GameStep, *subclasses(GameStep)}:
        if "resolve" in vars(cls):
            cls.resolve = wrap_resolve(vars(cls)["resolve"])

    # --- filters ----------------------------------------------------------------------------
    def wrap_filter(orig):
        @functools.wraps(orig)
        def method(self, *args, **kwargs):
            if counting():
                name = type(self).__name__
                cov.filters[name] += 1
                if cov.cur is not None:
                    cov.ran_filters[cov.cur][name] += 1
            return orig(self, *args, **kwargs)

        return method

    for cls in {FilterCondition, *subclasses(FilterCondition)}:
        for method in ("apply", "bind"):
            if method in vars(cls):
                setattr(cls, method, wrap_filter(vars(cls)[method]))

    return cov
