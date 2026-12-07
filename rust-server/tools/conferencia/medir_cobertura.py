"""Mede o que o motor Python executa numa partida: a cobertura dos efeitos de carta.

Usado pelo `trace_games.py` (que grava o resultado no campo `coverage` de cada partida).
A instrumentação é por fora: troca métodos em tempo de execução (monkeypatch) e só conta; o
código da referência não é editado e a partida não muda (a conferência confirma: as decisões
regravadas saem idênticas).

O que se conta (só na partida de verdade; o ensaio de ações, `probe`, fica à parte):

- `hooks[efeito][gancho]`: quantas vezes o gancho do efeito rodou (`build_steps`,
  `build_defense_steps` com resultado, `build_on_block_steps`, `get_passive_steps`,
  `should_offer_passive`, `get_action_prevention_reason`, `get_stat_auras` e
  `get_movement_aura` com resultado). `@ult` conta qualquer gancho do efeito chamado com o
  herói no nível 8 ou mais (a ultimate ligada); `get_action_prevention_reason=impede`, as
  chamadas que de fato proibiram a ação.
- `built[efeito][Passo]` e `built_filters[efeito][Filtro]`: quais classes de passo e de filtro
  as listas devolvidas por `build_*`/`get_passive_steps` do efeito têm (aninhadas incluídas),
  uma contagem por lista construída.
- `ran[efeito][Passo]` e `ran_filters[efeito][Filtro]`: quantas vezes cada classe, vinda do
  efeito, rodou até o fim (um passo que pede decisão conta quando termina; o filtro conta por
  consulta: `apply` e `bind`). Os passos que um passo do efeito cria na hora de rodar herdam a
  origem dele (o ataque cria a defesa, a seleção cria o aviso...).
- `probe[efeito][Passo]`: o mesmo que `ran`, mas dentro do ensaio do menu de ações.
- `steps[Passo]` e `filters[Filtro]`: a partida inteira, de qualquer origem.

Efeito é o id do efeito (`brutal_jab`); magia é `spell:<id>`. Nos mapas por efeito, o nome do
passo é a classe com o `prompt` do passo (dígitos viram `N`) quando ele tem um:
`SelectStep[Select adjacent unit to attack]`. Assim duas seleções da mesma carta contam à
parte. Em `steps` (a partida inteira) é só a classe.
"""

import collections
import functools
import re

TAG = "_cov_effect"  # chave em `__dict__` do passo: de que efeito ele veio
ULT_LEVEL = 8

# Ganchos que devolvem uma lista de passos.
STEP_HOOKS = ("build_steps", "build_defense_steps", "build_on_block_steps", "get_passive_steps",
              "get_steps")
OTHER_HOOKS = ("should_offer_passive", "get_action_prevention_reason")
AURA_HOOKS = ("get_stat_auras", "get_movement_aura")


class Coverage:
    def __init__(self):
        self.live_state = None  # a partida sendo gravada (as cópias do ensaio não contam)
        self.cur = None  # efeito do passo que está rodando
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
    """Instala os contadores (depois de `register_all_effects()`) e devolve o `Coverage`."""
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

    # --- percorrer passos e filtros ---------------------------------------------------------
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
        """Marca de que efeito vêm os passos (sem sobrescrever) e, se `count`, anota o que há."""

        def visit(step):
            step.__dict__.setdefault(TAG, effect)
            if count:
                cov.built[effect][label(step)] += 1
                for name in type(step).model_fields:
                    for flt in filters_in(step.__dict__.get(name)):
                        cov.built_filters[effect][type(flt).__name__] += 1

        walk_steps(steps, visit)

    # --- ganchos dos efeitos ----------------------------------------------------------------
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

    # --- passos -----------------------------------------------------------------------------
    def wrap_resolve(orig):
        @functools.wraps(orig)
        def resolve(self, state, context):
            if id(self) in cov.busy:  # `super().resolve()` de uma subclasse: já conta por fora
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

    # --- filtros ----------------------------------------------------------------------------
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
